<div align="center">

# ⚡ Syathir

**Opinionated, batteries-included fullstack & modular-monolith web framework for Rust.**
Built on **Axum 0.8**, **Tokio**, **Hyper**, and **`sqlx 0.9`** — with **`#![forbid(unsafe_code)]`** across all 9 crates.

[![CI](https://github.com/HarryFtrh/syathir/actions/workflows/ci.yml/badge.svg)](https://github.com/HarryFtrh/syathir/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/HarryFtrh/syathir?color=2563eb&label=version)](https://github.com/HarryFtrh/syathir/releases)
[![Rust 1.94+](https://img.shields.io/badge/rust-1.94%2B-orange.svg?logo=rust)](https://www.rust-lang.org)
[![Unsafe Forbidden](https://img.shields.io/badge/unsafe-forbid-16a34a.svg)](#why-syathir)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

[English](#english) · [Bahasa Indonesia](#bahasa-indonesia) · [Quick Start](#quick-start) · [Documentation](#documentation) · [Architecture](#architecture-at-a-glance)

</div>

---

## Benchmarks & Production Telemetry (`--release`)

| Metric | Measured Result (`v3.2.0`) |
|---|---|
| **Short Mixed Soak (25.2s)** *(24 concurrent clients · HTTP + PG write/read + Redis + 4 Queue workers)* | **2,179 req/s** (`54,975 reqs`, `p50=11.1ms`, `p95=27.3ms`, `p99=50.7ms`, `0` 5xx) |
| **Memory Footprint Under Load** | **18.0 MB RSS** (`0.28 MB` drift, `0` FD leak) |
| **Postgres 400k-Row `EXPLAIN ANALYZE`** *(100k rows/internal table)* | **0 `Seq Scan`** (`0.12 ms` queue pop, `0.17 ms` RBAC, `6.23 ms` FTS) |
| **In-Process Micro-Benchmarks** *(`cargo bench --bench hot_paths`)* | **4.16M ops/s** EventBus · **1.85M ops/s** Cache · **222K ops/s** Router |
| **Release Binary Size** *(single static-style executable)* | **~16 MB** (`full`) · **8–12 MB** (lean profile) |

> [!NOTE]
> **Benchmark Scope & Transparency:** Measured locally on Linux/WSL2 against containerized PostgreSQL 16 & Redis 7 with default SQLx pool (`max_connections=20`). The 25.2s run is a **short regression/smoke soak** (not a multi-hour endurance or PG autovacuum/bloat test), 400k rows validates index-plan correctness rather than 10M+ row ERP selectivity, and `hot_paths` numbers are in-memory micro-benchmarks (real end-to-end throughput is bounded by DB locks, network RTT, and query design). Run longer endurance soaks on your target hardware via `SOAK_DURATION_SECS=1800 cargo test --release -p syathir --features "full,testing" --test prod_soak_sustain -- --test-threads=1 --nocapture`.

---

## Architecture at a Glance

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

---

## English

### Why Syathir?

<table>
<tr>
<td width="50%" valign="top">

**🔋 Batteries-Included, Lean by Default**
Ships with 8 cohesive defaults (`postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`). Opt into `view`, `inertia`, `ssr`, `graphql`, `grpc`, `redis`, `sqlite`, `mysql`, `clickhouse`, `s3`, `smtp`, `oauth`, `passkey`, `meilisearch`, `elasticsearch`, `opensearch`, or `otlp` only when needed.

</td>
<td width="50%" valign="top">

**🧱 Modular Monolith → Microservice**
Organize code into strict domain modules (`Module` trait + `Contract<T>` + `EventBus` / `DatabaseOutbox`). Enforce zero cross-module internal imports with `syathir check`, and extract any module later via `syathir split module <name> [--grpc]`.

</td>
</tr>
<tr>
<td width="50%" valign="top">

**🛡️ Zero-Unsafe & Security-First**
`#![forbid(unsafe_code)]` in all 9 crates. Argon2id async hashing, typed `RbacSeeder`, multi-tenant `ScopedDb` + PostgreSQL RLS, RFC 6648 CSRF (`csrf-token`), DNS-pinning SSRF protection, Hyper Slowloris defense, and `syathir doctor` CVE auditing.

</td>
<td width="50%" valign="top">

**🚀 Enterprise Production Primitives**
Built-in `ServiceCircuitBreaker`, fencing-token `DistributedLock`, declarative `StateMachine` & multi-level `ApprovalChain`, chunked `RetentionRunner` (with S3 NDJSON archival), SaaS `EntitlementManager`, `ops_dashboard_router`, PDF/XLSX/QR, and Inertia (Vue 3 / Svelte 5 / React).

</td>
</tr>
</table>

### Quick Start

```bash
cargo install --path crates/syathir-cli
syathir new my_app
cd my_app
syathir db setup
syathir dev
```

```rust
use syathir::prelude::*;

#[derive(Debug, Clone, Serialize, Deserialize, Record)]
#[table("orders")]
pub struct Order {
    #[pk]
    pub id: i64,
    #[scope("tenant")]
    pub tenant_id: i64,
    pub status: String,
}

#[tokio::main]
async fn main() -> syathir::Result<()> {
    let app = syathir::boot().await?;

    // Compile-time typed columns + startup schema drift verification
    Order::verify_schema(app.state().db()).await?;

    app.route("/api/orders", get(|Extension(db): Extension<Db>| async move {
        let rows = db.table(Order::TABLE)
            .where_col_eq(Order::C_STATUS, "paid")
            .order_col_desc(Order::C_ID)
            .rows()
            .await?;
        ok(rows)
    }))
    .serve()
    .await
}
```

### Documentation

| Guide | What It Covers |
|---|---|
| [Getting Started](docs/GETTING_STARTED.md) | Installation, `syathir new`, layered `AppConfig` (`config/default.toml` + `.env`), Cargo feature flags |
| [HTTP, Inertia, GraphQL, gRPC & Ops](docs/HTTP_AND_INERTIA.md) | Routing, Auto-CRUD, validation, Inertia (Vue/Svelte/React), SSR, `view`, `EmbeddedAssets`, `graphql`, `grpc`, HTTP client, `/_ops` & `ops_dashboard_router` |
| [Database, ORM & Analytics](docs/DATABASE.md) | PostgreSQL / SQLite / MySQL / ClickHouse, `Record`, typed `QueryBuilder`, `Record::verify_schema`, read replica, RLS, `Migrator`, `SqlSeeder` |
| [Auth, OAuth & RBAC](docs/AUTH_AND_RBAC.md) | Sessions/JWT (Redis Cluster `{tag}`-safe), `syathir auth create-admin`, typed `RbacSeeder`, policies/ABAC, TOTP/Passkeys, OAuth2, Vue `v-can` |
| [Services & Enterprise Primitives](docs/SERVICES.md) | Cache, Rate Limiter, Queue/Workers, Scheduler, `ServiceCircuitBreaker`, `DistributedLock`, `StateMachine` & `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, Outbox, Mail, Storage/S3, Search, Feature Flags, Telemetry/OTLP |
| [CLI & Code Generation](docs/CLI_AND_CODEGEN.md) | Full space-separated CLI (`new`, `add`, `db`, `auth`, `schema`, `schema admin`, `split --grpc`, `queue`, `schedule`, `doctor`, `docs`) |
| [Testing & Production Soak](docs/TESTING.md) | `TestClient`, `refresh_database`, service fakes, hot-path benchmarks, and `prod_soak_sustain` |
| [Architecture](docs/ARCHITECTURE.md) | 9-crate workspace boundaries and internal boot/request lifecycle |
| [Conventions & 14-Point Audit](docs/CONVENTIONS.md) | Coding standards, modular boundaries, 14-point production audit checklist, and framework boundaries |
| [Schema Specification](docs/SCHEMA_SPEC.md) | Declarative `schema.syathir` DSL for Rust/SQL/OpenAPI/TypeScript/Admin codegen and drift detection |

> **AI Agent Ready:** This repository ships with an auto-indexed [Agent Skill](.agents/skills/syathir/SKILL.md) covering all 9 crates, 446 source files, 316 env vars, and the 14-point production audit checklist.

Other project docs: [CHANGELOG.md](CHANGELOG.md) · [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)

---

## Bahasa Indonesia

### Kenapa Syathir?

- **Lengkap sejak awal, tetap ramping**: 8 fitur default inti (`postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`). Fitur tambahan (`view`, `inertia`, `ssr`, `graphql`, `grpc`, `redis`, `sqlite`, `mysql`, `clickhouse`, `s3`, `smtp`, `oauth`, `passkey`, `meilisearch`, `elasticsearch`, `opensearch`, `otlp`) bersifat opt-in.
- **Modular monolith → microservice**: Pisahkan kode per domain modul (`Module` + `Contract<T>` + `EventBus`/`DatabaseOutbox`), jaga batas impor dengan `syathir check`, dan ekstrak kapan saja lewat `syathir split module <nama> [--grpc]`.
- **Tanpa `unsafe`, keamanan produksi bawaan**: `#![forbid(unsafe_code)]` di seluruh 9 crate, Argon2id async, `RbacSeeder` bertipe, multi-tenant `ScopedDb` + PostgreSQL RLS, CSRF RFC 6648 (`csrf-token`), DNS-pinning SSRF, proteksi Hyper Slowloris, dan audit CVE via `syathir doctor`.
- **Primitif Enterprise siap pakai**: `ServiceCircuitBreaker`, `DistributedLock` (fencing token + heartbeat), `StateMachine` & `ApprovalChain`, `RetentionRunner` (arsip NDJSON ke S3/LocalDisk), `EntitlementManager`, `ops_dashboard_router`, PDF/XLSX/QR, serta Inertia (Vue 3 / Svelte 5 / React).

### Mulai Cepat

```bash
cargo install --path crates/syathir-cli
syathir new my_app
cd my_app
syathir db setup
syathir dev
```

### Dokumentasi Lengkap

| Panduan | Isi |
|---|---|
| [Getting Started](docs/GETTING_STARTED.md) | Instalasi, `syathir new`, struktur folder, `AppConfig::load_layered` (`config/default.toml` + `.env`), daftar Cargo feature flags |
| [HTTP, Inertia, GraphQL, gRPC & Ops](docs/HTTP_AND_INERTIA.md) | Routing, Auto-CRUD, validasi, modul, Inertia (Vue/Svelte/React), SSR, `view`, `EmbeddedAssets`, `graphql`, `grpc`, HTTP client, dashboard `/_ops` & `ops_dashboard_router` |
| [Database, ORM & Analytics](docs/DATABASE.md) | PostgreSQL / SQLite / MySQL / ClickHouse, `Record`, typed `QueryBuilder`, `Record::verify_schema`, read replica, RLS, `Migrator`, `SqlSeeder` |
| [Auth, OAuth & RBAC](docs/AUTH_AND_RBAC.md) | Sesi/JWT (aman Redis Cluster `{tag}`), `syathir auth create-admin`, `RbacSeeder` bertipe, policy/ABAC, TOTP/Passkey, OAuth2, directive `v-can` |
| [Services & Primitif Enterprise](docs/SERVICES.md) | Cache, Rate Limiter, Queue/Worker, Scheduler, `ServiceCircuitBreaker`, `DistributedLock`, `StateMachine` & `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, Outbox, Mail, Storage/S3, Search, Feature Flags, Telemetry/OTLP |
| [CLI & Code Generation](docs/CLI_AND_CODEGEN.md) | Daftar lengkap perintah CLI (`new`, `add`, `db`, `auth`, `schema`, `schema admin`, `split --grpc`, `queue`, `schedule`, `doctor`, `docs`) |
| [Testing & Production Soak](docs/TESTING.md) | `TestClient`, `refresh_database`, service fake in-memory, benchmark hot-path, dan `prod_soak_sustain` |
| [Architecture](docs/ARCHITECTURE.md) | Arsitektur 9 crate workspace dan alur boot/request internal |
| [Conventions & 14-Point Audit](docs/CONVENTIONS.md) | Standar coding, isolasi modul, 14 kelas audit produksi, dan batasan framework |
| [Schema Specification](docs/SCHEMA_SPEC.md) | Sintaks `schema.syathir` untuk codegen Rust/SQL/OpenAPI/TypeScript/Admin & deteksi drift DB |

Dokumen lainnya: [CHANGELOG.md](CHANGELOG.md) · [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)
