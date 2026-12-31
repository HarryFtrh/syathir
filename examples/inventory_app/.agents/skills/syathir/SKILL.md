---
name: syathir
description: >-
  Project runbook and framework reference for inventory_app built on Syathir v3.2.0.
  Activate when creating modules, routes, models, migrations, auth/RBAC, background
  jobs, or debugging this Syathir application.
---

# inventory_app — Syathir v3.2.0 Skill

1. Read `AGENTS.md` in the project root for local conventions and CLI commands.
2. Run `syathir docs` (or inspect embedded docs via `syathir-cli`) to browse all 10 official framework guides (`GETTING_STARTED`, `ARCHITECTURE`, `CONVENTIONS`, `HTTP_AND_INERTIA`, `DATABASE`, `AUTH_AND_RBAC`, `SERVICES`, `CLI_AND_CODEGEN`, `SCHEMA_SPEC`, `TESTING`).
3. Enforce modular boundaries with `syathir check`, security/hygiene with `syathir doctor`, and formatting/lints with `cargo fmt --all -- --check && cargo clippy --all-targets -- -D warnings`.
4. Use `Model::COL_*` / `Model::C_*` / `Model::COLUMNS` & `Model::verify_schema(&db)` from `#[derive(Record)]`, `QueryBuilder::where_col_eq`, `App::route_layer` for matched-route middleware, `state.spawn_background(...)` for tracked background tasks, enterprise primitives (`ServiceCircuitBreaker`, `DistributedLock`, `StateMachine`, `ApprovalChain`, `RetentionRunner`, `EntitlementManager`, `ops_dashboard_router`), opt-in `graphql`/`grpc` features, and async helpers (`hash_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`) in handlers.
5. Audit every production change against all **14 engineering classes**: Race/Deadlock, Big-O/Lock Contention, OOM/FD/Task Leaks, Panic/Overflow, Security (Auth/RLS/SQLi/SSRF/Crypto/Upload), N+1 SQL/Redis/HTTP, Tokio Async-Blocking/Pool Starvation, Cross-Engine SQL Mismatch, Async Cancel/Drop-Safety, Idempotency/Retry-Storm/Thundering-Herd, Graceful Drain/Zero-Downtime Migrations, Monotonic/Server Clock Skew, Observability/Cardinality Hygiene, and Supply-Chain/Feature-Matrix builds.
6. **Never skip post-feature review**: any newly added module or refactor must undergo an independent line-by-line review and cross-engine/boundary tests (Postgres UUID/`TIMESTAMPTZ` vs SQLite/MySQL `DATETIME`, whitespace trimming on tokens/IDs, zero-amount probes, `--all-targets --all-features` + minimal feature builds) before commit.
7. Know framework boundaries upfront: terminate TLS & HTTP/2/3 at a reverse proxy (Caddy/Nginx/Cloudflare/ALB) in front of `App::serve()`, add app-level Kafka/NATS if streaming millions of events/sec, and implement thin vendor payment adapters using `PaymentWebhookVerifier`.
