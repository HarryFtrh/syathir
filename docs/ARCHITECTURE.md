> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](../LICENSE)**.

# Syathir Architecture Guide / Panduan Arsitektur Syathir

<p align="center">
  <strong>Comprehensive architectural reference, bounded contexts, and system paradigms in Syathir.</strong><br>
  <em>Panduan komprehensif arsitektur, batasan domain (bounded contexts), dan paradigma sistem di Syathir.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. Architectural Paradigms

#### A. The Spaghetti Monolith (Anti-Pattern)
Monolithic structures without strict boundaries: modules directly query other modules' private database tables, business logic is scattered inside HTTP controllers, and refactoring carries uncontrollable regression risks across the codebase.

#### B. Modular Monolith (Syathir Core Foundation)
A single deployment binary, a single process, and a unified database connection pool, with strictly enforced domain boundaries:

```text
                    Syathir Application (Process)
                                  │
       ┌──────────────────────────┼──────────────────────────┐
       ▼                          ▼                          ▼
  Auth Module                Billing Module             Catalog Module
(Bounded Context)          (Bounded Context)          (Bounded Context)
       │                          │                          │
       └──────────────────────────┼──────────────────────────┘
                                  ▼
                        PostgreSQL 17 Database
```

- **In-Process Communication**: Inter-module calls run through public `contracts.rs` functions, Rust traits, or typed `EventBus`, eliminating network hops and serialization overhead.
- **ACID Transactional Integrity**: Cross-domain workflows can participate in atomic database transactions without distributed two-phase commit overhead.
- **Resource Efficiency**: A single self-contained binary running in ~20–50 MB RAM with consolidated connection pooling.

#### C. Microservices (Targeted Extraction Path)
Independent binaries, isolated databases, and separate delivery pipelines:

```text
                           API Gateway / Ingress
                                     │
         ┌───────────────────────────┼───────────────────────────┐
         ▼                           ▼                           ▼
    Auth Service               Billing Service             Catalog Service
  (Syathir Binary)            (Syathir Binary)            (Syathir Binary)
         │                           │                           │
      Auth DB                     Billing DB                  Catalog DB
```

- **Trade-offs**: Network latency (5–20 ms), network partition failure modes, distributed tracing requirements, and eventual consistency complexity (Sagas).

### 2. Architecture Comparison Matrix

| Architectural Aspect | Modular Monolith (Syathir) | Microservices |
|---|---|---|
| **Deployment Units** | 1 standalone binary | Multiple services & repositories |
| **Communication Channel** | In-process function / In-memory EventBus | HTTP / gRPC / Remote Message Broker |
| **Communication Overhead** | **In-process memory call** | Network serialization & transport hop (5–20 ms) |
| **Transactional Integrity** | **Atomic ACID Transactions** | Eventual Consistency / Distributed Sagas |
| **Observability** | Unified stack traces & Tokio spans | Distributed tracing (OpenTelemetry) |
| **Multi-Tenancy** | **Opt-in Fail-Closed PostgreSQL RLS** | Database-per-tenant or service-level scoping |
| **Infrastructure Overhead** | Minimal (~30MB container image) | High (Multi-container Kubernetes clusters) |

### 3. Syathir Design Primitives

#### 1. Bounded Context (`syathir::module::Module`)
```rust
use syathir::module::Module;
use syathir::prelude::*;

pub struct BillingModule;

impl Module for BillingModule {
    fn name(&self) -> &'static str { "billing" }
    fn prefix(&self) -> &'static str { "/billing" }
    fn routes(&self) -> Router { routes::router() }

    fn register(&self, app: &mut App) {
        // Register dependency injection & service container entries
    }

    fn boot(&self, app: &App) {
        // Background schedules, event listeners, and post-boot tasks
    }
}
```

#### 2. Strict Cross-Module Contracts
- **FORBIDDEN**: Direct imports of internal models or private persistence logic (`use crate::modules::catalog::domain::*`).
- **REQUIRED**: Communication flows exclusively through `crate::modules::<name>::contracts`:
  ```rust
  use crate::modules::catalog::contracts as catalog_contracts;
  let product = catalog_contracts::get_product(&db, product_id).await?;
  ```

#### 3. Domain Event Bus (`syathir::event::EventBus`)
```rust
event_bus.dispatch(InvoicePaid { invoice_id: 101, tenant_id: 1, amount: 250.0 }).await?;
```


#### 4. Fail-Closed PostgreSQL Multi-Tenancy & Multi-Branch RLS
Syathir provides kernel-level PostgreSQL Row Level Security (RLS) via the `@tenant` directive:
```sql
ALTER TABLE invoices ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoices FORCE ROW LEVEL SECURITY;
CREATE POLICY invoices_tenant_isolation_policy ON invoices
    FOR ALL USING (
        tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
        AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint
    );
```
Both `tenant_id` and `location_id` are enforced with zero permissive NULL bypasses.

#### 5. Generic Hierarchical Scope Architecture
Syathir decouples scoping and multi-tenancy from application-specific domain fields (`tenant_id`, `location_id`). Instead, developers define generic, hierarchical scopes in `.syathir` DSL:

```syathir
scope organization
scope branch parent organization

model Order {
    id uuid @primary
    branch_id id @scope(branch)
    name string
}
```

- **Compile-Time IR & RLS**: Syathir IR calculates the scope hierarchy and automatically generates dynamic fail-closed PostgreSQL RLS policies matching the declared scopes (e.g. `organization_id`, `branch_id`).
- **Generic Scope Context**: In `syathir-http`, `ScopeContext<M: ScopeMarker>` provides type-safe, generic extraction of scope parameters from request headers, subdomains, or claims.

#### 6. Modular App Extension Traits
To prevent `App` from becoming a monolithic "god trait", Syathir splits application capabilities into fine-grained, feature-gated extension traits implemented on `App`:

- `AppCoreExt`: Shared extension registration (`app.with_extension(...)`); module mounting is provided by `AppModules` (`app.module(...)`) and container access via `app.services()`.
- `AppDatabaseExt`: Database connection pool registration (`app.with_database(db)`). Feature: `orm`.
- `AppAuthExt`: Authentication engine and service container integration. Feature: `auth`.
- `AppInertiaExt`: Inertia.js configuration and SSR assets. Feature: `inertia`.
- `AppViewExt`: Template rendering and view engine. Feature: `inertia`.
- `AppMailExt`: Mail driver and queue dispatching. Feature: `services`.
- `AppStorageExt`: Object storage disks (Local, S3). Feature: `services`.
- `AppQueueExt`: Job processing and worker pools. Feature: `services`.
- `AppNotifyExt`: Multi-channel notification delivery. Feature: `services`.

Developers can import specific traits or use `syathir::prelude::*` for seamless extension access.

#### 7. Dependency Injection (DI) & Contract Boundaries
Syathir establishes a clear boundary between application-level dependency injection and HTTP request-scoped extraction:

1. **Application-Level DI (`syathir_core::ServiceContainer`)**:
   - Manages singleton, transient, and in-process service instances.
   - Configured in `Module::register(app: &mut App)` and accessed via `app.services()` or `app.resolve::<T>()`.
   - Used for background workers, command-line jobs, event listeners, and inter-module contracts.

2. **HTTP Request Extraction (`Contract<T>` & `Extension<T>`)**:
   - `Contract<T>` is an Axum extractor that checks request extensions first. If not found, it falls back to the application `ServiceContainer`.
   - Allows request-level overriding/mocking of domain contracts for testing or specialized middleware pipelines.
   - Cross-module contracts (e.g., `OrderContract`, `PaymentContract`) decouple callers from concrete domain implementations.

#### 8. 9-Crate Workspace Map (`#![forbid(unsafe_code)]`)
Every crate in the Syathir workspace enforces `#![forbid(unsafe_code)]` at the compiler level, organized into 9 acyclic crates:

- **`syathir-core`**: Runtime config (`AppConfig::load_layered`), typed errors, DI `ServiceContainer`, `DomainEvent`, `DomainKeyRing`/HKDF crypto, `UuidV7`, W3C trace context, proxy helpers, and upload magic-byte checks. Zero optional Cargo features (`default = []`).
- **`syathir-redis`**: Leaf crate with zero internal workspace dependencies, providing `SharedRedisConn` (cached, auto-reconnecting, epoch-tracked multiplexed Redis connection helper).
- **`syathir-macros`**: Procedural macros (`#[syathir::main]`, `#[syathir::job]`, `#[syathir::controller]`, `#[derive(Record)]`, `#[derive(FromRow)]`, `#[derive(ApiResource)]`).
- **`syathir-orm`**: Pure `sqlx 0.9` native ORM (`Record`, `ModelQuery`, `QueryBuilder`, `RowExt` shorthands `s`/`i`/`f`/`b`, disk & embedded `Migrator`/`SqlSeeder`, `preload_has_many`/`preload_belongs_to`/`preload_many_to_many`, CTEs, `UNION`, JSONB, optimistic `#[version]`, factories, soft-delete, audit, fail-closed RLS, opt-in ClickHouse).
- **`syathir-http`**: Axum 0.8 HTTP layer (`App`, `RouteGroup`, `define_routes!`, `module` + `define_module!`, cross-module `Contract<T>` & `ServiceContract`, `i18n` locale/translator/formatting & middleware, `validation` with `FormRequest`/`Password`/`Validated*`, `EmbeddedAssets`, `ops_router` actuator dashboard, `realtime/` with `BroadcastHub`/Redis Pub/Sub/SSE/WebSocket channel protocol, `export/` with `CsvBuilder`/`Ndjson`/`XlsxBuilder`/`PrintDocument`, `inertia/` + `view`, `telemetry/` with Prometheus/OTLP/Inspector & `LOG_FILE` daily rotation, `OpenApiBuilder`, security & signed URLs).
- **`syathir-auth`**: Argon2id password hashing, bearer/cookie sessions, `User`, `Authorized<P>` + `define_policy!`, `Gate`, `Policy`, fail-closed `RbacPolicy`, typed `RbacSeeder`, TOTP 2FA, Passkey/WebAuthn, OAuth2 PKCE, and JWKS.
- **`syathir-services`**: Feature-gated application services (`storage` Local/Memory/S3/Encrypted, `cache` Memory/DB/Redis + SWR/SingleFlight, `queue` Memory/DB/Redis + `JobChain`/Batches/DLQ, durable `workflow`, `schedule`, `mail` SMTP & HTTP drivers, `notify` Mail/DB/Webhook/Slack/Telegram/WhatsApp, `search` DB/Meilisearch/OpenSearch/Elasticsearch, `feature` Memory/DB/Redis, `limiter` Memory/DB/Redis, `event` CloudEvents + `DatabaseOutbox`).
- **`syathir-cli`**: Single-library CLI (`syathir` & `cargo-syathir`) for scaffolding, `.syathir` Schema DSL compiler, `schema admin` Vue/RBAC codegen, `split module --grpc`, LSP, `dev` runner (`--with-worker` + Vite), `repl`, `doctor` (with `cargo-audit`), `auth create-admin`, and `db`/`queue`/`schedule`/`env`/`add`/`backup` commands.
- **`syathir`**: Umbrella facade, `boot()`, `run()`, `prelude`, batteries-included default with clean driver opt-in flags (`redis`, `s3`, `smtp`, `inertia`, etc.), and HTTP `testing` harness.

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Paradigma Arsitektur

#### A. Spaghetti Monolith (Anti-Pattern)
Struktur monolit tanpa batasan domain yang jelas: modul secara langsung mengakses tabel database privat modul lain, logika bisnis bercampur aduk di dalam controller HTTP, dan setiap perubahan kode membawa risiko regresi yang sulit diprediksi di seluruh sistem.

#### B. Modular Monolith (Fondasi Utama Syathir)
Satu executable binary mandiri, satu proses aplikasi, dan satu pool koneksi database terpadu dengan batasan domain (*bounded contexts*) yang ditegakkan secara ketat:

```text
                    Aplikasi Syathir (1 Proses)
                                  │
       ┌──────────────────────────┼──────────────────────────┐
       ▼                          ▼                          ▼
  Modul Auth                 Modul Billing              Modul Catalog
(Bounded Context)          (Bounded Context)          (Bounded Context)
       │                          │                          │
       └──────────────────────────┼──────────────────────────┘
                                  ▼
                        Database PostgreSQL 17
```

- **Komunikasi In-Process Cepat**: Pemanggilan antar-modul berjalan melalui fungsi publik `contracts.rs`, trait Rust, atau `EventBus` dalam satu proses, tanpa beban serialisasi JSON/Protobuf atau hop jaringan.
- **Integritas Transaksi ACID**: Alur kerja lintas domain dapat berjalan di dalam transaksi database atomik tanpa kerumitan *two-phase commit* terdistribusi.
- **Efisiensi Sumber Daya**: File binary mandiri yang hemat memori (~20–50 MB RAM) dengan satu pool koneksi database terpusat.

#### C. Microservices (Jalur Ekstraksi Bertahap)
Binary independen, database terisolasi, dan pipeline deployment terpisah untuk masing-masing modul:

```text
                           API Gateway / Ingress
                                     │
         ┌───────────────────────────┼───────────────────────────┐
         ▼                           ▼                           ▼
    Service Auth               Service Billing             Service Catalog
  (Binary Syathir)            (Binary Syathir)            (Binary Syathir)
         │                           │                           │
      DB Auth                     DB Billing                  DB Catalog
```

- **Konsekuensi Arsitektur**: Tambahan latensi jaringan (5–20 ms), risiko kegagalan parsial jaringan (*network partitions*), kebutuhan pelacakan terdistribusi (*distributed tracing*), dan konsistensi eventual (Sagas).

### 2. Matriks Perbandingan Arsitektur

| Aspek Arsitektur | Modular Monolith (Syathir) | Microservices |
|---|---|---|
| **Unit Deployment** | 1 binary mandiri | Banyak service & repositori |
| **Kanal Komunikasi** | Pemanggilan fungsi in-process / EventBus | HTTP / gRPC / Message Broker eksternal |
| **Overhead Komunikasi** | **Panggilan fungsi memori (in-process)** | Hop jaringan & serialisasi data (5–20 ms) |
| **Integritas Transaksi** | **Transaksi Atomik ACID** | Konsistensi Eventual / Distributed Sagas |
| **Observabilitas** | Stack trace tunggal & span Tokio terpadu | Distributed tracing (OpenTelemetry) |
| **Multi-Tenancy** | **Fail-Closed PostgreSQL RLS** | Database-per-tenant atau filter manual di service |
| **Overhead Infrastruktur** | Sangat minimal (~30MB container image) | Tinggi (Cluster Kubernetes multi-container) |

### 3. Primitif Desain Syathir

#### 1. Bounded Context (`syathir::module::Module`)
```rust
use syathir::module::Module;
use syathir::prelude::*;

pub struct BillingModule;

impl Module for BillingModule {
    fn name(&self) -> &'static str { "billing" }
    fn prefix(&self) -> &'static str { "/billing" }
    fn routes(&self) -> Router { routes::router() }

    fn register(&self, app: &mut App) {
        // Mendaftarkan service & dependensi ke DI container
    }

    fn boot(&self, app: &App) {
        // Scheduler latar belakang, listener event, dan aksi pasca-boot
    }
}
```

#### 2. Kontrak Publik Antar-Modul yang Ketat
- **DILARANG**: Mengimpor model internal atau logika persistensi privat modul lain (`use crate::modules::catalog::domain::*`).
- **WAJIB**: Komunikasi hanya melalui kontrak `crate::modules::<name>::contracts`:
  ```rust
  use crate::modules::catalog::contracts as catalog_contracts;
  let product = catalog_contracts::get_product(&db, product_id).await?;
  ```

#### 3. Domain Event Bus (`syathir::event::EventBus`)
```rust
event_bus.dispatch(InvoicePaid { invoice_id: 101, tenant_id: 1, amount: 250.0 }).await?;
```


#### 4. Multi-Tenancy & Multi-Branch Fail-Closed PostgreSQL RLS
Syathir menyediakan isolasi data tingkat kernel PostgreSQL Row Level Security (RLS) melalui direktif `@tenant`:
```sql
ALTER TABLE invoices ENABLE ROW LEVEL SECURITY;
ALTER TABLE invoices FORCE ROW LEVEL SECURITY;
CREATE POLICY invoices_tenant_isolation_policy ON invoices
    FOR ALL USING (
        tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
        AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint
    );
```
Kolom `tenant_id` dan `location_id` ditegakkan secara mutlak tanpa celah bypass NULL permisif.

#### 5. Arsitektur Scope Generik & Hierarkis
Syathir memisahkan konsep scoping dan multi-tenancy dari istilah domain spesifik aplikasi (`tenant_id`, `location_id`). Developer dapat mendefinisikan scope hierarkis generik secara deklaratif di dalam DSL `.syathir`:

```syathir
scope organization
scope branch parent organization

model Order {
    id uuid @primary
    branch_id id @scope(branch)
    name string
}
```

- **Compile-Time IR & Kebijakan RLS**: IR Syathir menghitung rantai pohon scope dan secara otomatis menghasilkan migrasi SQL PostgreSQL RLS Fail-Closed yang sesuai dengan scope yang dideklarasikan (misalnya `organization_id`, `branch_id`).
- **Generic Scope Context**: Di `syathir-http`, `ScopeContext<M: ScopeMarker>` menyediakan ekstraksi parameter scope yang type-safe dari header HTTP, subdomain, atau token claims.

#### 6. Modular App Extension Traits
Untuk mencegah `App` menjadi "god trait" monolitik, Syathir memecah kemampuan framework menjadi trait ekstensi modular yang diaktifkan melalui Cargo features pada `App`:

- `AppCoreExt`: Registrasi extension bersama (`app.with_extension(...)`); pemasangan modul disediakan `AppModules` (`app.module(...)`) dan akses container via `app.services()`.
- `AppDatabaseExt`: Registrasi pool koneksi database (`app.with_database(db)`). Feature: `orm`.
- `AppAuthExt`: Integrasi engine autentikasi dan service auth. Feature: `auth`.
- `AppInertiaExt`: Konfigurasi Inertia.js dan rendering SSR. Feature: `inertia`.
- `AppViewExt`: Template engine dan rendering view HTML. Feature: `inertia`.
- `AppMailExt`: Driver pengiriman email dan antrean email. Feature: `services`.
- `AppStorageExt`: Disk penyimpanan objek (Local, S3). Feature: `services`.
- `AppQueueExt`: Pemrosesan antrean job latar belakang. Feature: `services`.
- `AppNotifyExt`: Pengiriman notifikasi multi-kanal. Feature: `services`.

Developer dapat mengimpor trait spesifik yang dibutuhkan atau mengimpor `syathir::prelude::*` untuk akses instan ke seluruh ekstensi aktif.

#### 7. Batasan Dependency Injection (DI) & Kontrak Antar-Modul
Syathir menegakkan pemisahan yang jelas antara Dependency Injection tingkat aplikasi dan ekstraksi request HTTP:

1. **Application-Level DI (`syathir_core::ServiceContainer`)**:
   - Mengelola instans singleton, transient, dan in-process service.
   - Didaftarkan pada siklus hidup `Module::register(app: &mut App)` dan diakses via `app.services()` atau `app.resolve::<T>()`.
   - Digunakan oleh worker background, runner CLI, event listener, dan penyedia kontrak antar-modul.

2. **HTTP Request Extraction (`Contract<T>` & `Extension<T>`)**:
   - `Contract<T>` bertindak sebagai extractor Axum yang pertama kali memeriksa request extensions. Jika tidak ditemukan, ia otomatis melakukan fallback ke `ServiceContainer` aplikasi.
   - Memungkinkan overriding/mocking kontrak domain pada level per-request untuk kebutuhan pengujian integrasi atau pipeline middleware khusus.
   - Kontrak antar-modul (seperti `OrderContract`, `PaymentContract`) memastikan modul independen dari implementasi konkret modul lain.

#### 8. Peta 9 Crate Workspace (`#![forbid(unsafe_code)]`)
Seluruh 9 crate di dalam workspace Syathir mengunci `#![forbid(unsafe_code)]` pada level kompilator tanpa circular dependency:

- **`syathir-core`**: Config runtime (`AppConfig::load_layered`), error terstruktur, DI `ServiceContainer`, `DomainEvent`, kripto `DomainKeyRing`/HKDF, `UuidV7`, konteks trace W3C, helper proxy, serta validasi magic-byte upload. Nol Cargo feature opsional (`default = []`).
- **`syathir-redis`**: Leaf crate tanpa dependensi workspace internal yang menyediakan `SharedRedisConn` (helper koneksi Redis multiplexed yang di-cache, auto-reconnect, dan dilacak epoch-nya).
- **`syathir-macros`**: Procedural macro (`#[syathir::main]`, `#[syathir::job]`, `#[syathir::controller]`, `#[derive(Record)]`, `#[derive(FromRow)]`, `#[derive(ApiResource)]`).
- **`syathir-orm`**: Native ORM berbasis pure `sqlx 0.9` (`Record`, `ModelQuery`, `QueryBuilder`, shorthand `RowExt` `s`/`i`/`f`/`b`, `Migrator`/`SqlSeeder` disk & embedded, `preload_has_many`/`preload_belongs_to`/`preload_many_to_many`, CTE, `UNION`, JSONB, optimistic `#[version]`, factory, soft-delete, audit, fail-closed RLS, opt-in ClickHouse).
- **`syathir-http`**: Layer HTTP Axum 0.8 (`App`, `RouteGroup`, `define_routes!`, `module` + `define_module!`, kontrak lintas-modul `Contract<T>` & `ServiceContract`, `i18n` locale/translator/format angka & mata uang serta middleware, `validation` dengan `FormRequest`/`Password`/`Validated*`, `EmbeddedAssets`, dashboard actuator `ops_router`, `realtime/` dengan `BroadcastHub`/Redis Pub/Sub/SSE/protokol channel WebSocket, `export/` dengan `CsvBuilder`/`Ndjson`/`XlsxBuilder`/`PrintDocument`, `inertia/` + `view`, `telemetry/` dengan Prometheus/OTLP/Inspector & rotasi `LOG_FILE` harian, `OpenApiBuilder`, security & signed URLs).
- **`syathir-auth`**: Hashing Argon2id, sesi bearer/cookie, `User`, `Authorized<P>` + `define_policy!`, `Gate`, `Policy`, `RbacPolicy` fail-closed, typed `RbacSeeder`, 2FA TOTP, Passkey/WebAuthn, OAuth2 PKCE, dan JWKS.
- **`syathir-services`**: Layanan aplikasi di balik feature flag (`storage` Local/Memory/S3/Encrypted, `cache` Memory/DB/Redis + SWR/SingleFlight, `queue` Memory/DB/Redis + `JobChain`/Batch/DLQ, durable `workflow`, `schedule`, `mail` SMTP & HTTP driver, `notify` Mail/DB/Webhook/Slack/Telegram/WhatsApp, `search` DB/Meilisearch/OpenSearch/Elasticsearch, `feature` Memory/DB/Redis, `limiter` Memory/DB/Redis, `event` CloudEvents + `DatabaseOutbox`).
- **`syathir-cli`**: CLI single-library (`syathir` & `cargo-syathir`) untuk scaffolding, kompilator `.syathir` Schema DSL, codegen `schema admin` Vue/RBAC, `split module --grpc`, LSP, runner `dev` (`--with-worker` + Vite), `repl`, `doctor` (termasuk `cargo-audit`), `auth create-admin`, serta subcommand `db`/`queue`/`schedule`/`env`/`add`/`backup`.
- **`syathir`**: Facade utama, `boot()`, `run()`, `prelude`, default siap pakai dengan flag driver eksternal yang bersih (`redis`, `s3`, `smtp`, `inertia`, dll.), dan harness `testing` HTTP.

