# `inventory_app` — Fullstack Syathir Modular Monolith Example

Scaffolded **100% through the `syathir` CLI** (`syathir new` + `syathir schema generate --inertia --modular`):

- **Laravel-style Rust migrations (`src/database/migrations/`)**: `Schema::create` + `Blueprint` + `RustMigrator` generated automatically for `users`, `inventory_items`, and `orders` (zero raw SQL, cross-engine PostgreSQL/SQLite/MySQL).
- **Idempotent database seeder (`src/database/seeders.rs`)**: `seed_all(&db)` seeds the initial `admin@example.com` user (Argon2id) and exports `DEFAULT_PERMISSIONS`.
- **PostgreSQL RLS SQL migrations (`db/migrations/`)**: auto-indexed `@scope(tenant)` columns + Fail-Closed PostgreSQL RLS policies.
- **Bounded modules (`src/modules/{user,inventory_item,order}/`)**: `AuthUser` RBAC, `ScopedDb` tenant isolation, `FormReq` validation, `CreatedResult`.
- **Vue 3 + Inertia pages (`web/pages/{User,InventoryItem,Order}/{Index,Show,Form}.vue`)** + TypeScript types (`web/types/*.ts`).

## Exact CLI Workflow

```bash
syathir new inventory_app
cd inventory_app
syathir schema generate --inertia --modular
syathir check
cargo test
```
