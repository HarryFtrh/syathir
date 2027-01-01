# inventory_app — Syathir v3.2.0 Agent & Engineering Guide

## Architecture & Conventions
- **Modular Monolith**: Organize domain slices under `src/modules/<domain>/` (`mod.rs`, `contracts.rs`, `controllers.rs`, `models.rs`, `repositories.rs`, `requests.rs`, `resources.rs`, `services.rs`). Never import another module's private internal layers — communicate only via `contracts.rs`, `Contract<T>`, or `EventBus`/`DatabaseOutbox`. Verify with `syathir check`.
- **Frontend Modes & Client Integration**:
  - **Inertia (`--frontend vue|svelte|react`)**: all pages live under the single canonical `web/pages/` directory (never create `src/modules/*/pages/`). Add `--vexa-ui` (with `vue` or `svelte`) to selectively pull Vexa `styles/` + 65 `V*` components + Tailwind CSS v4 into `web/`.
  - **Vexa SPA + API (`--frontend vexa-vue|vexa-svelte`)**: pure API Rust backend (no `inertia`) + Vexa SPA in `web/` (`web/src/views/` or `web/src/routes/`).
  - **External SPA / Axios / `fetch` (`--api`)**: set `withCredentials: true`, `xsrfCookieName: '_syathir_csrf'`, `xsrfHeaderName: 'csrf-token'` (RFC 6648), and allow the frontend origin in `CORS_ALLOWED_ORIGINS`.
- **Zero Unsafe**: Keep `#![forbid(unsafe_code)]`.
- **Layered Config**: Defaults live in `config/default.toml`, overridden by `config/{APP_ENV}.toml` and `.env` / OS environment variables (`AppConfig::load_layered(".")`).
- **Database & Seeding**:
  - Default database is PostgreSQL (`sqlx 0.9`).
  - Query API passes `&db` first: `Model::query(&db).where_eq(Model::COL_ID, id).paginate(1, 20).await?`. Use generated `Model::COL_*`, `Model::C_*`, `Model::COLUMNS`, and `escape_like_prefix()` for prefix `LIKE` queries.
  - Rust Blueprint migrations live in `db/migrations/YYYY_MM_DD_HHMMSS_*.rs` and are registered in `db/migrations/mod.rs` (generate with `syathir add migration <name>`, or pass `--sql` only when raw SQL is needed); transactional SQL seeders live in `db/seeders/*.sql`.
  - Sync RBAC roles/permissions with typed `syathir::auth::RbacSeeder` (0 raw SQL) and provision admin accounts with `syathir auth create-admin` (Argon2id, zero plaintext credentials in repo).
- **Async & Graceful Shutdown**:
  - Use `hash_password_async` / `verify_password_async`, `parse_xlsx_async`, `PdfDocument::render_async`, and `UploadedFile::validate_max_size_async` in async handlers.
  - Spawn background tasks via `state.spawn_background(...)` and mount `AuditFileSink` via `app.with_audit_sink(sink)` for automatic graceful drain on `SIGTERM`.
- **Security**:
  - CSRF uses RFC 6648 header `csrf-token` and cookie `_syathir_csrf`.
  - `DB_AUTO_ENSURE_TABLES` defaults to `false` in production; run `syathir db init-system && syathir db migrate`.
  - Hyper Slowloris & drain env vars: `HTTP_HEADER_READ_TIMEOUT_SECS` (10), `HTTP_MAX_CONNECTIONS` (4096), `HTTP_PRE_DRAIN_DELAY_MS` (0; set 2000-5000 in K8s).
- **CLI Commands** (space-separated): `syathir dev`, `syathir check`, `syathir docs`, `syathir db setup|migrate|seed|init-system`, `syathir auth create-admin`, `syathir add <kind> <name> -m <module>`, `syathir schema generate|admin|diff|drift`, `syathir split module <name> [--grpc]`, `syathir doctor`.
- **Testing**: Use `syathir::testing::TestClient` (with `.acting_as(User::new(id, email, name))`, `.with_csrf(...)`) and `syathir::testing::refresh_database("db/migrations")`.
