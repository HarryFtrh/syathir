<div align="center">

# ⚡ Syathir

**Batteries-included Rust modular monolith — with enforceable module boundaries, multi-tenant security by default, and a clean path to gRPC extraction.**

Built on **Axum 0.8**, **Tokio**, **Hyper**, and **`sqlx 0.9`** · **`#![forbid(unsafe_code)]`** across all 9 crates.

[![CI](https://github.com/HarryFtrh/syathir/actions/workflows/ci.yml/badge.svg)](https://github.com/HarryFtrh/syathir/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/HarryFtrh/syathir?color=2563eb&label=version)](https://github.com/HarryFtrh/syathir/releases)
[![Rust 1.94+](https://img.shields.io/badge/rust-1.94%2B-orange.svg?logo=rust)](https://www.rust-lang.org)
[![Unsafe Forbidden](https://img.shields.io/badge/unsafe-forbid-16a34a.svg)](#3-killer-features)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[English](#english) · [Bahasa Indonesia](#bahasa-indonesia) · [60s Quickstart](#60-second-quickstart) · [1-Module Migration](docs/MIGRATION_GUIDE.md) · [Documentation](#documentation)

</div>

---

## Proof Strip (`v3.2.0` · `--release`)

| Metric | Measured Result |
|---|---|
| **Short Mixed Soak (25.2s)** *(24 concurrent clients · HTTP + PG write/read + Redis + 4 Queue workers)* | **2,179 req/s** (`54,975 reqs`, `p50=11.1ms`, `p95=27.3ms`, `p99=50.7ms`, `0` 5xx) |
| **Memory & FD Stability** | **18.0 MB RSS** (`0.28 MB` drift, `0` FD leak) |
| **Postgres 400k-Row `EXPLAIN ANALYZE`** *(100k rows/internal table)* | **0 `Seq Scan`** (`0.12 ms` queue pop, `0.17 ms` RBAC, `6.23 ms` FTS) |
| **In-Process Micro-Benchmarks** *(`cargo bench --bench hot_paths`)* | **4.16M ops/s** EventBus · **1.85M ops/s** Cache · **222K ops/s** Router |
| **Release Binary Size** *(single executable)* | **~16 MB** (`full`) · **8–12 MB** (lean profile) |

> [!NOTE]
> **Benchmark Scope & Transparency:** Measured locally on Linux/WSL2 against containerized PostgreSQL 16 & Redis 7 with default SQLx pool (`max_connections=20`). The 25.2s run is a **short regression/smoke soak** (not a multi-hour endurance or PG autovacuum/bloat test), 400k rows validates index-plan correctness rather than 10M+ row ERP selectivity, and `hot_paths` numbers are in-memory micro-benchmarks (real end-to-end throughput is bounded by DB locks, network RTT, and query design). Run longer endurance soaks on your target hardware via `SOAK_DURATION_SECS=1800 cargo test --release -p syathir --features "full,testing" --test prod_soak_sustain -- --test-threads=1 --nocapture`.

---

## English

### The Pain Syathir Eliminates

- **Coming from Laravel:** Day-1 productivity is great, but large monoliths quickly lose domain boundaries; heavy concurrency, strict outbox/fencing locks, and memory ceilings demand layers of external tuning.
- **Coming from raw Axum:** Performance and control are great, but you spend months assembling multi-tenant RLS, approval chains, fencing locks, transactional outbox, CSRF/SSRF/Slowloris hardening, and Inertia glue code from scratch.

Syathir removes that **security debt, modular drift, and enterprise glue code** while keeping Rust's speed and tiny memory footprint.

### 3 Killer Features

1. **Enforced Modularity & Clean Extraction**
   Slice domains with `Module` + `Contract<T>` + `DatabaseOutbox`. Block illegal cross-module imports in CI via `syathir check`, and extract any hot module later with `syathir split module <name> [--grpc]`.
2. **Zero-Unsafe Security & Multi-Tenancy by Default**
   `#![forbid(unsafe_code)]` across all 9 crates. Built-in `ScopedDb` + PostgreSQL RLS, Argon2id async hashing, RFC 6648 CSRF (`csrf-token`), DNS-pinning SSRF protection, Hyper Slowloris defense, and `syathir doctor` CVE auditing.
3. **Enterprise Primitives + Fullstack Inertia**
   Production-tested `StateMachine`, multi-level `ApprovalChain`, fencing-token `DistributedLock`, `ServiceCircuitBreaker`, chunked `RetentionRunner` (with S3 NDJSON archival), SaaS `EntitlementManager`, `ops_dashboard_router`, PDF/XLSX/QR, and Inertia (Vue 3 / Svelte 5 / React).

```mermaid
flowchart LR
    Client["Web / Mobile / gRPC / GraphQL"] --> Edge["Hyper HTTP/1.1 + Slowloris Guard<br/>(or Tonic HTTP/2 gRPC)"]
    Edge --> Router["Axum Router + Middleware<br/>(Auth, RBAC, CSRF, Rate Limit, Idempotency, Metrics)"]
    Router --> Mods["Modular Monolith Domains<br/>(Module Trait · Contract&lt;T&gt; · syathir check)"]
    Mods --> ORM["syathir-orm (sqlx 0.9)<br/>Record · Typed QueryBuilder · RLS · ReplicatedDb"]
    Mods --> Svc["syathir-services<br/>Queue · Outbox · Cache · Locks · Circuit Breaker · Search"]
    ORM --> DB[("PostgreSQL / MySQL / SQLite<br/>ClickHouse")]
    Svc --> Infra[("Redis Cluster · S3 / RustFS<br/>Meilisearch / OpenSearch / ES")]
```

### 60-Second Quickstart

```bash
cargo install --path crates/syathir-cli
syathir new my_app && cd my_app
syathir db setup && syathir dev
```

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("orders")]
pub struct Order {
    #[pk] pub id: i64,
    #[scope("tenant")] pub tenant_id: i64,
    pub status: String,
}

#[tokio::main]
async fn main() -> syathir::Result<()> {
    let app = syathir::boot().await?;
    Order::verify_schema(app.state().db()).await?; // fail-fast schema drift check

    app.route("/api/orders", get(|Extension(db): Extension<Db>| async move {
        let rows = db.table(Order::TABLE)
            .where_col_eq(Order::C_STATUS, "paid")
            .order_col_desc(Order::C_ID)
            .rows().await?;
        ok(rows)
    }))
    .serve().await
}
```

### Default Profile & Opt-In Compatibility Matrix

- **Default (8 cohesive features):** `postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros` *(or disable defaults for a lean microservice: `--no-default-features --features postgres`)*.

| Category | Opt-In Cargo Features |
|---|---|
| **Databases & OLAP** | `sqlite`, `mysql`, `clickhouse` |
| **Frontend & Transports** | `view`, `inertia`, `ssr`, `graphql`, `grpc` |
| **Distributed Infra** | `redis` *(Cluster `{tag}`-safe)*, `s3`, `smtp`, `otlp` |
| **Auth & Search** | `oauth`, `passkey`, `meilisearch`, `opensearch`, `elasticsearch` |

### Try It Safely: One-Module Migration Proof

You don't need a full rewrite to evaluate Syathir. Follow our step-by-step **[One-Module Migration Playbook (`inventory`)](docs/MIGRATION_GUIDE.md)** to strangle a single bounded context from Laravel or raw Axum with `ScopedDb` + RLS, `DatabaseOutbox`, `ApprovalChain`, `DistributedLock`, and `syathir check` parity verification.

### Documentation

| Guide | What It Covers |
|---|---|
| [Getting Started](docs/GETTING_STARTED.md) | Installation, `syathir new`, layered `AppConfig` (`config/default.toml` + `.env`), Cargo feature flags |
| [One-Module Migration Guide](docs/MIGRATION_GUIDE.md) | Strangler Fig migration playbook (`inventory` module from Laravel / raw Axum → Syathir) |
| [HTTP, Inertia, GraphQL, gRPC & Ops](docs/HTTP_AND_INERTIA.md) | Routing, Auto-CRUD, validation, Inertia (Vue/Svelte/React), SSR, `view`, `EmbeddedAssets`, `graphql`, `grpc`, HTTP client, `/_ops` & `ops_dashboard_router` |
| [Database, ORM & Analytics](docs/DATABASE.md) | PostgreSQL / SQLite / MySQL / ClickHouse, `Record`, typed `QueryBuilder`, `Record::verify_schema`, read replica, RLS, `Migrator`, `SqlSeeder` |
| [Auth, OAuth & RBAC](docs/AUTH_AND_RBAC.md) | Sessions/JWT (Redis Cluster `{tag}`-safe), `syathir auth create-admin`, typed `RbacSeeder`, policies/ABAC, TOTP/Passkeys, OAuth2, Vue `v-can` |
| [Services & Enterprise Primitives](docs/SERVICES.md) | Cache, Rate Limiter, Queue/Workers, Scheduler, `ServiceCircuitBreaker`, `DistributedLock`, `StateMachine` & `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, Outbox, Mail, Storage/S3, Search, Feature Flags, Telemetry/OTLP |
| [CLI & Code Generation](docs/CLI_AND_CODEGEN.md) | Full space-separated CLI (`new`, `add`, `db`, `auth`, `schema`, `schema admin`, `split --grpc`, `queue`, `schedule`, `doctor`, `docs`) |
| [Testing & Production Soak](docs/TESTING.md) | `TestClient`, `refresh_database`, service fakes, hot-path benchmarks, and `prod_soak_sustain` |
| [Architecture](docs/ARCHITECTURE.md) | 9-crate workspace boundaries and internal boot/request lifecycle |
| [Conventions & 14-Point Audit](docs/CONVENTIONS.md) | Coding standards, modular boundaries, 14-point production audit checklist, and framework boundaries |
| [Schema Specification](docs/SCHEMA_SPEC.md) | Declarative `schema.syathir` DSL for Rust/SQL/OpenAPI/TypeScript/Admin codegen and drift detection |

> **AI Agent Ready:** Ships with an auto-indexed [Agent Skill](.agents/skills/syathir/SKILL.md) covering all 9 crates, 446 source files, 316 env vars, and the 14-point production audit checklist.

Other docs: [CHANGELOG.md](CHANGELOG.md) · [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)

---

## Bahasa Indonesia

### Masalah Nyata yang Dihilangkan Syathir

- **Dari Laravel:** Produktivitas awal kencang, tapi monolith besar mudah kehilangan batas domain; *concurrency* tinggi, *fencing lock/outbox* ketat, dan batas memori menuntut *tuning* berlapis.
- **Dari Axum polos:** Performa dan kontrol mantap, tapi *multi-tenant RLS*, *approval chain*, *fencing lock*, *outbox*, *hardening* CSRF/SSRF/Slowloris, dan *Inertia* harus dirakit sendiri dari nol.

### 3 Keunggulan Utama

1. **Modularitas Terpaksa & Jalur Ekstrak ke gRPC:** `Module` + `Contract<T>` + `DatabaseOutbox`, diaudit otomatis di CI lewat `syathir check`, dan siap diekstrak lewat `syathir split module <nama> [--grpc]`.
2. **Zero-Unsafe & Keamanan Multi-Tenant Bawaan:** `#![forbid(unsafe_code)]` di 9 crate, `ScopedDb` + PostgreSQL RLS, Argon2id async, CSRF RFC 6648, DNS-pinning SSRF, Hyper Slowloris guard, dan `syathir doctor`.
3. **Primitif Enterprise + Inertia:** `StateMachine`, `ApprovalChain`, `DistributedLock` (fencing token), `ServiceCircuitBreaker`, `RetentionRunner` (arsip NDJSON S3/LocalDisk), `EntitlementManager`, `ops_dashboard_router`, PDF/XLSX/QR, serta Vue 3 / Svelte 5 / React.

### Mulai Aman dengan Migrasi 1 Modul (`inventory`)

Tidak perlu *rewrite* seluruh aplikasi sekaligus — ikuti **[Panduan Migrasi 1 Modul (`inventory`)](docs/MIGRATION_GUIDE.md)** untuk memindahkan satu *bounded context* dulu (*Strangler Fig*) dari Laravel atau Axum dengan *parity check* saldo & *tail latency* yang terukur.

```bash
cargo install --path crates/syathir-cli
syathir new my_app && cd my_app
syathir db setup && syathir dev
```

Seluruh panduan teknis tersedia pada tabel [Documentation](#documentation) di atas (masing-masing dokumen dilengkapi versi **English** & **Bahasa Indonesia**).
