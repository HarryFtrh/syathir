# Syathir v3.2.0

> Opinionated, batteries-included fullstack & modular-monolith web framework for Rust on Axum & `sqlx 0.9` — `#![forbid(unsafe_code)]`.

[English](#english) | [Bahasa Indonesia](#bahasa-indonesia)

---

## English

### Why Syathir?

- **Batteries-included PostgreSQL-first default**: Ships with 8 cohesive default features (`postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`). Opt into `view`, `inertia`, `ssr`, `graphql`, `grpc`, `redis`, `sqlite`, `mysql`, `clickhouse`, `s3`, `smtp`, `oauth`, `passkey`, `meilisearch`, `elasticsearch`, `opensearch`, or `otlp` only when needed (or disable default features for a lean microservice).
- **Fullstack & API-ready**: Built-in Inertia (Vue 3 default, Svelte 5, React 18), server-side `view` templates, single-binary `EmbeddedAssets`, and OpenAPI 3.1 / TypeScript codegen.
- **Zero-unsafe, security-first**: Argon2id passwords, typed `RbacSeeder` (0 raw SQL), `syathir auth create-admin`, RFC 6648 `csrf-token`, `syathir doctor` CVE audit, and redacted runtime `/_ops` dashboard.
- **Modular monolith → microservice**: Slice apps by domain modules, and extract any module with `syathir split module <name> [--grpc]`.

### Quick Start

```bash
cargo install --path crates/syathir-cli
syathir new my_app
cd my_app
syathir db setup
syathir dev
```

### Complete Documentation (What You Can Use & How)

| Guide | Covers |
|---|---|
| [Getting Started](docs/GETTING_STARTED.md) | Installation, `syathir new`, project layout, `AppConfig::load_layered` (`config/default.toml` + `.env`), Cargo feature flags |
| [HTTP, Inertia, Views & Ops](docs/HTTP_AND_INERTIA.md) | Routing, Auto-CRUD, validation, modules, Inertia (Vue/Svelte/React), SSR, `view`, `EmbeddedAssets`, GraphQL (`graphql`), gRPC (`grpc`), HTTP client, `/_ops` & `ops_dashboard_router` |
| [Database, ORM & Analytics](docs/DATABASE.md) | PostgreSQL / SQLite / MySQL / ClickHouse, `Model` & typed `QueryBuilder`, `Record::verify_schema`, read replica, transactions, `Migrator` (disk & embedded), `SqlSeeder` |
| [Auth, OAuth & RBAC](docs/AUTH_AND_RBAC.md) | Sessions/JWT (Redis Cluster `{tag}`-safe), `syathir auth create-admin`, typed `RbacSeeder`, policies/ABAC, 2FA/Passkeys, device sessions, OAuth2, Vue `v-can` |
| [Services & Telemetry](docs/SERVICES.md) | Cache, Rate Limiter, Queue & Workflows, Scheduler, `ServiceCircuitBreaker`, `DistributedLock`, `StateMachine` & `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, Event Outbox, Mail/SMTP, Notifications, Storage/S3, Search (FTS/Meilisearch/OpenSearch/ES), Feature Flags, Audit, i18n, OTLP & `LOG_FILE` daily rotation |
| [CLI & Code Generation](docs/CLI_AND_CODEGEN.md) | Full v3.0 space-separated CLI reference (`new`, `add`, `db`, `auth`, `schema`, `schema admin`, `split --grpc`, `queue`, `schedule`, `doctor`) |
| [Testing Guide](docs/TESTING.md) | `TestClient`, `TestResponse`, `acting_as`, CSRF/cookie helpers, and in-memory service fakes |
| [Architecture](docs/ARCHITECTURE.md) | Workspace crate boundaries and internal request/boot lifecycle |
| [Conventions](docs/CONVENTIONS.md) | Coding standards, modular layout, error handling, and security rules |
| [Schema Specification](docs/SCHEMA_SPEC.md) | Declarative `schema.syathir` syntax for codegen, OpenAPI, TypeScript, admin panel, and drift detection |

Other root docs: [CHANGELOG.md](CHANGELOG.md) · [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)

---

## Bahasa Indonesia

### Kenapa Syathir?

- **Default lengkap berbasis PostgreSQL**: Hadir dengan 8 fitur default inti (`postgres`, `auth`, `services`, `documents`, `http-client`, `validation`, `telemetry`, `macros`). Fitur tambahan seperti `view`, `inertia`, `ssr`, `graphql`, `grpc`, `redis`, `sqlite`, `mysql`, `clickhouse`, `s3`, `smtp`, `oauth`, `passkey`, `meilisearch`, `elasticsearch`, `opensearch`, dan `otlp` cukup diaktifkan saat dibutuhkan (atau matikan `default-features` untuk microservice ramping).
- **Fullstack & siap API**: Inertia bawaan (default Vue 3, juga mendukung Svelte 5 & React 18), template `view`, single-binary `EmbeddedAssets`, serta codegen OpenAPI 3.1 & TypeScript.
- **Tanpa `unsafe`, keamanan bawaan**: Password Argon2id, `RbacSeeder` bertipe (tanpa raw SQL), `syathir auth create-admin`, header CSRF RFC 6648 (`csrf-token`), audit CVE via `syathir doctor`, dan dashboard `/_ops` dengan sensor env otomatis.
- **Modular monolith → microservice**: Pisahkan kode per domain modul, lalu ekstrak kapan saja lewat `syathir split module <nama> [--grpc]`.

### Mulai Cepat

```bash
cargo install --path crates/syathir-cli
syathir new my_app
cd my_app
syathir db setup
syathir dev
```

### Dokumentasi Lengkap (Semua Fitur & Cara Pakainya)

| Panduan | Isi |
|---|---|
| [Getting Started](docs/GETTING_STARTED.md) | Instalasi, `syathir new`, struktur folder, `AppConfig::load_layered` (`config/default.toml` + `.env`), daftar Cargo feature flags |
| [HTTP, Inertia, Views & Ops](docs/HTTP_AND_INERTIA.md) | Routing, Auto-CRUD, validasi, modul, Inertia (Vue/Svelte/React), SSR, `view`, `EmbeddedAssets`, GraphQL (`graphql`), gRPC (`grpc`), HTTP client, dashboard `/_ops` & `ops_dashboard_router` |
| [Database, ORM & Analytics](docs/DATABASE.md) | PostgreSQL / SQLite / MySQL / ClickHouse, `Model` & typed `QueryBuilder`, `Record::verify_schema`, read replica, transaksi, `Migrator` (disk & embedded), `SqlSeeder` |
| [Auth, OAuth & RBAC](docs/AUTH_AND_RBAC.md) | Sesi/JWT (aman Redis Cluster `{tag}`), `syathir auth create-admin`, `RbacSeeder` bertipe, policy/ABAC, 2FA/Passkey, device session, OAuth2, directive `v-can` |
| [Services & Telemetry](docs/SERVICES.md) | Cache, Rate Limiter, Queue & Workflow, Scheduler, `ServiceCircuitBreaker`, `DistributedLock`, `StateMachine` & `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, Event Outbox, Mail/SMTP, Notifikasi, Storage/S3, Search (FTS/Meilisearch/OpenSearch/ES), Feature Flags, Audit, i18n, OTLP & rotasi `LOG_FILE` harian |
| [CLI & Code Generation](docs/CLI_AND_CODEGEN.md) | Daftar lengkap perintah CLI v3.0 (`new`, `add`, `db`, `auth`, `schema`, `schema admin`, `split --grpc`, `queue`, `schedule`, `doctor`) |
| [Testing Guide](docs/TESTING.md) | `TestClient`, `TestResponse`, `acting_as`, helper CSRF/cookie, dan service fake in-memory |
| [Architecture](docs/ARCHITECTURE.md) | Arsitektur internal crate workspace dan alur boot/request |
| [Conventions](docs/CONVENTIONS.md) | Standar coding, struktur modul, error handling, dan aturan keamanan |
| [Schema Specification](docs/SCHEMA_SPEC.md) | Spesifikasi sintaks `schema.syathir` untuk codegen, OpenAPI, TypeScript, admin panel, dan deteksi drift DB |

Dokumen lainnya: [CHANGELOG.md](CHANGELOG.md) · [SECURITY.md](SECURITY.md) · [CONTRIBUTING.md](CONTRIBUTING.md)
