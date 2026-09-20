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

- **Zero-Latency In-Memory Communication**: Inter-module calls run through public `api.rs` functions or typed `EventBus`. Execution latency is sub-microsecond ($< 1\ \mu\text{s}$) with zero network serialization penalties.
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

- **Trade-offs**: Network latency ($5\text{--}20\text{ ms}$), network partition failure modes, distributed tracing requirements, and eventual consistency complexity (Sagas).

### 2. Architecture Comparison Matrix

| Architectural Aspect | Modular Monolith (Syathir) | Microservices |
|---|---|---|
| **Deployment Units** | 1 standalone binary | Multiple services & repositories |
| **Communication Channel** | In-process function / In-memory EventBus | HTTP / gRPC / Remote Message Broker |
| **Communication Latency** | **$< 1\ \mu\text{s}$ (Zero-cost memory)** | $5\text{--}20\text{ ms}$ (Network hop + serialization) |
| **Transactional Integrity** | **Atomic ACID Transactions** | Eventual Consistency / Distributed Sagas |
| **Observability** | Unified stack traces & Tokio spans | Distributed tracing (OpenTelemetry) |
| **Multi-Tenancy** | **Opt-in Fail-Closed PostgreSQL RLS** | Database-per-tenant or service-level scoping |
| **Infrastructure Overhead** | Minimal (~30MB container image) | High (Multi-container Kubernetes clusters) |

### 3. Syathir Design Primitives

#### 1. Bounded Context (`syathir_module::Module`)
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
- **REQUIRED**: Communication flows exclusively through `crate::modules::<name>::api`:
  ```rust
  use crate::modules::catalog::api as catalog_api;
  let product = catalog_api::get_product(&db, product_id).await?;
  ```

#### 3. Domain Event Bus (`syathir_core::events::EventBus`)
```rust
event_bus.publish(InvoicePaid { invoice_id: 101, tenant_id: 1, amount: 250.0 });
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

- **Komunikasi In-Memory Bebas Latensi**: Pemanggilan antar-modul berjalan melalui fungsi publik `api.rs` atau `EventBus`. Latensi sub-mikrodetik ($< 1\ \mu\text{s}$) tanpa beban serialisasi jaringan.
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

- **Konsekuensi Arsitektur**: Tambahan latensi jaringan ($5\text{--}20\text{ ms}$), risiko kegagalan parsial jaringan (*network partitions*), kebutuhan pelacakan terdistribusi (*distributed tracing*), dan konsistensi eventual (Sagas).

### 2. Matriks Perbandingan Arsitektur

| Aspek Arsitektur | Modular Monolith (Syathir) | Microservices |
|---|---|---|
| **Unit Deployment** | 1 binary mandiri | Banyak service & repositori |
| **Kanal Komunikasi** | Pemanggilan fungsi in-process / EventBus | HTTP / gRPC / Message Broker eksternal |
| **Latensi Komunikasi** | **$< 1\ \mu\text{s}$ (Memori lokal)** | $5\text{--}20\text{ ms}$ (Hop jaringan & serialisasi) |
| **Integritas Transaksi** | **Transaksi Atomik ACID** | Konsistensi Eventual / Distributed Sagas |
| **Observabilitas** | Stack trace tunggal & span Tokio terpadu | Distributed tracing (OpenTelemetry) |
| **Multi-Tenancy** | **Fail-Closed PostgreSQL RLS** | Database-per-tenant atau filter manual di service |
| **Overhead Infrastruktur** | Sangat minimal (~30MB container image) | Tinggi (Cluster Kubernetes multi-container) |

### 3. Primitif Desain Syathir

#### 1. Bounded Context (`syathir_module::Module`)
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
- **WAJIB**: Komunikasi hanya melalui kontrak `crate::modules::<name>::api`:
  ```rust
  use crate::modules::catalog::api as catalog_api;
  let product = catalog_api::get_product(&db, product_id).await?;
  ```

#### 3. Domain Event Bus (`syathir_core::events::EventBus`)
```rust
event_bus.publish(InvoicePaid { invoice_id: 101, tenant_id: 1, amount: 250.0 });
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
