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
      contracts.rs    # ONLY permitted cross-module public contract & events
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
  migrations/         # Rust Blueprint migrations (YYYY_MM_DD_HHMMSS_*.rs + mod.rs) or opt-in .sql
  seeders/            # Laravel-style Rust seeders (database_seeder.rs + mod.rs) or opt-in .sql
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

- When module A needs data from module B: `use crate::modules::payments::contracts;`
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
      contracts.rs    # SATU-SATUNYA kontrak publik yang boleh diakses modul lain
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

- Ketika modul A membutuhkan data dari modul B: `use crate::modules::payments::contracts;`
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

### Standar Audit Produksi (15 Kelas Wajib) & Batasan Framework

Setiap kontributor maupun AI agent yang membangun aplikasi di atas Syathir wajib memverifikasi **15 kelas kualitas produksi secara eksplisit**:

1. **Race Condition, TOCTOU & Deadlock** — cegah *check-then-act*, *stale-owner resurrection*, *lost update*, dan *lock-order inversion* dengan fencing token monotonik (`DistributedLock`, `DatabaseQueue::ack_fenced`), `FOR UPDATE SKIP LOCKED`, optimistic `#[version]`, Lua atomik, dan urutan lock konsisten.
2. **Big-O Complexity (Time, Space, Query Plan & Lock Contention)** —
   - *Time*: hot path `O(1)`/`O(log N)`, larang nested loop `O(N²)`, `retain()` per-request, dan ReDoS `O(2^N)`.
   - *Space*: hindari clone koleksi/buffer `O(N)` per request atau buffering stream penuh ke RAM (gunakan streaming `O(1)` memory).
   - *DB Query Plan*: cegah `Seq Scan` `O(N)` (indeks semua kolom `@scope`, FK, dan filter panas) serta pakai cursor/keyset pagination `O(log N)` untuk data besar.
   - *Concurrency*: shard hot map, critical section lock `O(1)`, dan dilarang menahan lock melewati `.await`.
3. **OOM & Unbounded Memory / FD / Task Leaks** — batasi kapasitas semua map/cache/queue (`max_entries`, `max_bytes`), prune aman saat penuh, batasi ukuran body/stream/ZIP/XLSX/PDF/gambar, dan spawn task lewat `state.spawn_background(...)` (`TaskTracker`) + semaphore.
4. **Panic, Integer/Time Overflow & UTF-8 Slice Safety** — nol `.unwrap()`/`.expect()` pada input eksternal; pakai `checked_*`/`saturating_*`/`clamp`, `Instant::checked_add` (bukan `Instant + Duration`), dan slicing UTF-8 aman (`char_indices`/`len_utf8()`, bukan `+ 1` byte mentah).
5. **Security (Auth, Tenant/RLS, SQLi, SSRF, Crypto, Upload, Command/Arg Injection)** — `IsolationScopes` + `ScopedDb` + PostgreSQL `ENABLE/FORCE RLS`, parameterized SQL + `validate_sql_ident` + `escape_like_prefix`, DNS-pinning SSRF, constant-time SHA-256 compare (+ `.trim()`), `Zeroizing` + AAD, magic-byte upload, CSRF RFC 6648, security headers di semua status (`200`/`401`/`500`/`503`), serta pemisah `--` & validasi argumen pada subprocess (`git`, `pg_dump`, `sqlite3`).
6. **N+1 SQL / Redis / HTTP Fan-Out** — larang query/HTTP di dalam loop; batch SQL (`IN`, multi-row `INSERT`, `EagerSchema`), pipeline Redis (`{tag}` untuk Cluster), dan fan-out paralel terbatasi (`JoinSet`/`join_all` + semaphore).
7. **Tokio Async-Blocking & Pool Starvation** — offload CPU & blocking IO (`hash_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`, `EncryptedDisk >= 64 KiB`), set `lock_timeout`, `statement_timeout`, dan bounded DB pool.
8. **Silent Logic Bugs, Lexer/Parser Edge Cases & Cross-Engine SQL Mismatch** — bedakan dialek Postgres (`$1`, `TIMESTAMPTZ`, `UUID`, cast RLS `::uuid`/`::text`/`::bigint`), MySQL (`?`, `ON DUPLICATE KEY`), dan SQLite (`YYYY-MM-DD HH:MM:SS`); panggil `Record::verify_schema(&db)`; trim input sebelum dedup/quorum/token compare.
9. **Cancel-Safety & Drop-Safety Async Rust** — drop `Future` di tengah `.await` (timeout/disconnect/`tokio::select!`) wajib melepas lock (`LockGuard`), probe circuit breaker, dan transaksi secara bersih; lepas mutex guard sebelum `.await`.
10. **Idempotency, Retry Storm & Thundering Herd** — mutasi & DDL wajib idempotent (`IdempotencyStore`, `DatabaseOutbox`, `DROP POLICY IF EXISTS` sebelum `CREATE POLICY`), bungkus panggilan eksternal dengan `ServiceCircuitBreaker` + backoff ber-jitter, dan gunakan `SingleFlight`.
11. **Graceful Shutdown, Zero-Downtime Rolling Deploy & Schema Compatibility** — migrasi expand-contract, bungkus DDL RLS multi-statement Postgres dalam 1 transaksi agar tidak ada jeda lockout, jaga `listener.accept()` aktif selama `HTTP_PRE_DRAIN_DELAY_MS` saat `/ready` flip `503`, dan drain HTTP + `BackgroundTasks` + `OtlpExporterHandle` + `AuditFileSink`.
12. **Clock Skew, Timezone & Monotonic Time** — pakai `Instant` monotonik (+ clamp `checked_add`) untuk TTL/limiter lokal, jam server DB/Redis (`NOW()`/`TIME`) untuk lease terdistribusi, dan UTC untuk penyimpanan waktu.
13. **Observability Hygiene & High-Cardinality Explosion** — redaksi secret/PII/URL kredensial di log & respons `500`, mount `metrics_middleware` via `App::route_layer` (`MatchedPath`), dan larang label unbounded (`user_id`, raw URL, IP) di Prometheus.
14. **Supply-Chain, Reproducible Build & Feature-Matrix** — kunci `Cargo.lock` (`--locked`), jalankan `syathir doctor` (`cargo-audit`) + `deny.toml`, `#![forbid(unsafe_code)]`, nol hardcode template pihak ketiga/path lokal, dan pastikan build lean, default, opt-in (`graphql,grpc`), serta `--all-features` bebas warning.
15. **Architecture, Folder & Feature Overlap (Anti Tumpang Tindih)** — satu jalur kanonik per fungsi tanpa duplikasi: satu `db/migrations/` + `db/seeders/` (didukung `.sql` & Blueprint `.rs` oleh `syathir check`), shared auth/headers di `ops.rs`/`ops_ui.rs`, `DistributedLock` kanonik di atas adapter lock, tanpa duplikasi config frontend saat menarik template eksternal (`vexa-vue`/`vexa-svelte`), dan nol drift versi/API di dokumentasi.

**Batasan yang Tidak Built-In (Rencanakan di Level Aplikasi/Infrastruktur):**
- **TLS & HTTP/2/3 publik**: terminasi di reverse proxy (Caddy/Nginx/Cloudflare/ALB) di depan `App::serve()` (atau pakai `--features grpc` untuk HTTP/2 gRPC).
- **Event Streaming jutaan pesan/detik**: tambahkan client Kafka / NATS JetStream / Pulsar di level aplikasi jika melebihi kapasitas Postgres/Redis Queue.
- **SDK Payment Gateway spesifik vendor**: implementasikan adapter tipis (Midtrans/Xendit/Stripe) memakai trait `PaymentWebhookVerifier` + `PaymentEvent`.
- **Scaling data ultra-besar**: gunakan PgBouncer, DB sharding, Redis Cluster, CDN, dan autoscaling Kubernetes sesuai kebutuhan trafik.
