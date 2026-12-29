> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](../LICENSE)**.

# Syathir Conventions / Konvensi Pengembangan

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Core Philosophy
Syathir is an opinionated application kit built on top of **Axum** for engineering teams who demand clear conventions, uniform structure, and maintainable enterprise patterns. 

Our architectural default is the **Modular Monolith**: a single deployment artifact, strict internal module isolation, and clean extraction boundaries ready to split into independent microservices only when traffic or organizational scale warrants it. (See [ARCHITECTURE.md](ARCHITECTURE.md)).

### Framework Diff vs Typical Rust Stacks

| Typical Rust Architecture | Syathir Framework |
|---|---|
| Basic deserialization extractor only | **FormRequest** with automatic `authorize()` + `validate()` |
| Raw manual `Serialize` implementations | **API Resource** DTOs with conditional `when()` attributes |
| Ad-hoc, fragmented Tower middleware chains | Structured **Pipeline** pattern |
| Direct `std::fs` or manual AWS S3 SDK calls | Unified **Storage::disk** abstraction |
| Manual HMAC calculation for signed links | Native **Signed URL** generation and verification |
| Flat, sprawling `src/` directory | Strict **Modules** with automated `syathir split` scaffolding |
| Manual SQL dialect strings | Dialect-aware ORM with strict Fail-Closed multi-tenant RLS |

### Application Directory Structure (`syathir new`)

```text
src/
  main.rs             # Application composition root (boot, register modules, serve)
  config.rs           # Strongly typed configuration loaded from .env
  bin/                # Worker / scheduler / CLI helper binaries
  modules/            # Bounded Contexts (Pure Modular Monolith slices)
    mod.rs
    <module_name>/
      mod.rs          # Module lifecycle & router registration (implements Module)
      api.rs          # ONLY permitted cross-module public contract & events
      controllers.rs  # Axum HTTP controllers & route handlers
      models.rs       # Domain models & database entities
      repositories.rs # Typed database queries backed by DbExec & Record
      requests.rs     # FormRequest input validation & authorization DTOs
      resources.rs    # API response Resource transformers
      services.rs     # Internal domain business logic
      pages/          # Optional Inertia.js frontend pages (when Inertia is enabled)
services/             # Extracted microservices via `syathir split module <name> [--grpc]`
config/default.toml   # Layered config defaults (overridden by config/{APP_ENV}.toml & .env)
db/
  migrations/         # SQL migration files (-- migrate:up and -- migrate:down)
  seeders/            # Transactional SQL seeders tracked in `syathir_seeders`
storage/              # Local disk storage, spooling, and cache files
views/                # HTML templates and layouts (View Engine)
public/               # Static public assets (CSS, JS, images, favicon)
.env                  # Environment configuration
```

### Module Isolation Rules

```rust
App::new()
    .module(&modules::users::UsersModule)
    .module(&modules::payments::PaymentsModule)
    .serve()
    .await?;
```

- When module A needs data from module B: `use crate::modules::payments::api;`
- **Strict Prohibition**: Never import internal layer files (`controllers`, `models`, `repositories`, `requests`, `resources`, `services`) across modules.
- When extraction is required: `syathir split module payments` scaffolds `services/payments/`.

### FormRequest Validation & Authorization

```rust
use async_trait::async_trait;
use serde::Deserialize;
use validator::Validate;
use syathir::prelude::{ApiResponse, FormReq, FormRequest, HttpResult}; // re-exported from syathir_http::validation

#[derive(Deserialize, Validate)]
pub struct StorePostRequest {
    #[validate(length(min = 1, max = 255))]
    pub title: String,
    #[validate(length(min = 10))]
    pub content: String,
}

#[async_trait]
impl FormRequest for StorePostRequest {
    async fn authorize(&self) -> bool {
        // Enforce authorization checks; returning false immediately yields HTTP 403 Forbidden
        true
    }
}

async fn store(
    FormReq(req): FormReq<StorePostRequest>,
) -> HttpResult<ApiResponse<serde_json::Value>> {
    // Process strictly validated and authorized payload
    Ok(ApiResponse::ok(serde_json::json!({ "status": "created" })))
}
```

- If `authorize()` returns `false` → **HTTP 403 Forbidden**.
- If validation fails → **HTTP 422 Unprocessable Entity** with uniform JSON error schema `{ "success": false, "message": "...", "errors": { ... } }`.

### CLI Workflow

```bash
syathir new myapp               # Scaffolds fresh modular project
syathir add module billing      # Adds bounded context module
syathir add controller Invoice  # Generates controller with standard REST routes
syathir db migrate              # Applies pending database migrations (or `syathir db setup` for migrate + seed)
syathir split module billing    # Extracts module into standalone service (add --grpc for tonic + .proto)
```

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Filosofi Inti
Syathir adalah kit aplikasi beropini (*opinionated*) di atas **Axum** untuk tim rekayasa perangkat lunak yang membutuhkan konvensi terstruktur, keseragaman kode, dan pola enterprise yang mudah dirawat.

Arsitektur default Syathir adalah **Modular Monolith**: satu unit deployment mandiri, isolasi internal modul yang ketat, dan batasan domain yang bersih serta siap dipisahkan menjadi microservice independen hanya ketika kebutuhan skala trafik atau organisasi menuntutnya. (Lihat [ARCHITECTURE.md](ARCHITECTURE.md)).

### Perbandingan vs Ekosistem Rust Konvensional

| Ekosistem Rust Konvensional | Framework Syathir |
|---|---|
| Hanya extractor deserialisasi standar | **FormRequest** otomatis dengan `authorize()` + `validate()` |
| Implementasi `Serialize` manual tanpa standar | DTO **API Resource** dengan filter kondisional `when()` |
| Rantai middleware Tower yang tercerai-berai | Pola **Pipeline** yang rapi dan terstruktur |
| Pemanggilan `std::fs` atau SDK S3 manual | Abstraksi terpadu **Storage::disk** |
| Perhitungan HMAC manual untuk link terverifikasi | Pembuatan dan verifikasi native **Signed URL** |
| Direktori `src/` datar tanpa batas domain | **Modul** domain ketat dengan scaffolding `syathir split` |
| String query SQL manual tanpa isolasi | ORM multi-dialek dengan PostgreSQL Fail-Closed RLS ketat |

### Tata Letak Direktori Aplikasi (`syathir new`)

```text
src/
  main.rs             # Titik masuk komposisi aplikasi (boot, register modul, serve)
  config.rs           # Konfigurasi strongly-typed dari berkas .env
  bin/                # Binary bantu worker / scheduler / CLI
  modules/            # Bounded Contexts (Vertical Slice Modular Monolith)
    mod.rs
    <nama_modul>/
      mod.rs          # Implementasi siklus hidup & registrasi router modul (implements Module)
      api.rs          # SATU-SATUNYA kontrak publik yang boleh diakses modul lain
      controllers.rs  # Controller & handler endpoint Axum
      models.rs       # Model domain & entitas database
      repositories.rs # Query database bertipe dengan DbExec & Record
      requests.rs     # DTO validasi & otorisasi FormRequest
      resources.rs    # Transformer respons API Resource
      services.rs     # Logika bisnis internal domain
      pages/          # Halaman frontend Inertia.js opsional (jika Inertia aktif)
services/             # Microservice hasil ekstraksi `syathir split module <nama> [--grpc]`
config/default.toml   # Default konfigurasi berlapis (ditimpa config/{APP_ENV}.toml & .env)
db/
  migrations/         # File migrasi SQL (-- migrate:up dan -- migrate:down)
  seeders/            # File SQL seeder transaksional (tercatat di `syathir_seeders`)
storage/              # Penyimpanan disk lokal, spool berkas, dan cache
views/                # Template HTML dan layout (View Engine)
public/               # Aset publik statis (CSS, JS, gambar, favicon)
.env                  # Konfigurasi environment
```

### Aturan Isolasi Modul

```rust
App::new()
    .module(&modules::users::UsersModule)
    .module(&modules::payments::PaymentsModule)
    .serve()
    .await?;
```

- Ketika modul A membutuhkan data dari modul B: `use crate::modules::payments::api;`
- **Larangan Keras**: Dilarang mengimpor file lapisan internal (`controllers`, `models`, `repositories`, `requests`, `resources`, `services`) lintas modul.
- Saat pemisahan dibutuhkan: `syathir split module payments` men-generate folder `services/payments/`.

### Validasi & Otorisasi FormRequest

```rust
use async_trait::async_trait;
use serde::Deserialize;
use validator::Validate;
use syathir::prelude::{ApiResponse, FormReq, FormRequest, HttpResult}; // re-exported from syathir_http::validation

#[derive(Deserialize, Validate)]
pub struct StorePostRequest {
    #[validate(length(min = 1, max = 255))]
    pub title: String,
    #[validate(length(min = 10))]
    pub content: String,
}

#[async_trait]
impl FormRequest for StorePostRequest {
    async fn authorize(&self) -> bool {
        // Cek otorisasi; jika mengembalikan false langsung menghasilkan HTTP 403 Forbidden
        true
    }
}

async fn store(
    FormReq(req): FormReq<StorePostRequest>,
) -> HttpResult<ApiResponse<serde_json::Value>> {
    // Memproses data yang telah lolos otorisasi dan validasi secara penuh
    Ok(ApiResponse::ok(serde_json::json!({ "status": "created" })))
}
```

- Jika `authorize()` mengembalikan `false` → **HTTP 403 Forbidden**.
- Jika validasi gagal → **HTTP 422 Unprocessable Entity** dengan skema error JSON seragam `{ "success": false, "message": "...", "errors": { ... } }`.

### Alur Kerja CLI

```bash
syathir new myapp               # Membuat proyek modular baru
syathir add module billing      # Menambahkan modul bounded context baru
syathir add controller Invoice  # Membuat controller dengan rute REST standar
syathir db migrate              # Menjalankan migrasi database yang belum dieksekusi (atau `syathir db setup` untuk migrate + seed)
syathir split module billing    # Mengekstrak modul menjadi microservice terpisah (tambah --grpc untuk tonic + .proto)
```