# `inventory_app` — Fullstack Syathir Modular Monolith Example

Scaffolded **100% through the `syathir` CLI** (`syathir new` + `syathir schema generate --inertia --modular`):

- **Single database folder (`db/`)**:
  - `db/migrations/*.sql` — PostgreSQL migrations for `users`, `inventory_items`, and `orders` with auto-indexed `@scope(tenant)` columns and Fail-Closed PostgreSQL RLS (`syathir db migrate`).
  - `db/seeders/0001_initial_seed.sql` — SQL seeder executed by `syathir db seed` / `syathir db setup` (plus `syathir auth create-admin` for the first Argon2id admin account).
- **Bounded modules (`src/modules/{user,inventory_item,order}/`)**: `AuthUser` RBAC, `ScopedDb` tenant isolation, `FormReq` validation, `CreatedResult`.
- **Vue 3 + Inertia pages (`web/pages/{User,InventoryItem,Order}/{Index,Show,Form}.vue`)** + TypeScript types (`web/types/*.ts`).

## Exact CLI Workflow

```bash
syathir new inventory_app
cd inventory_app
syathir schema generate --inertia --modular
syathir db setup
syathir auth create-admin
syathir check
cargo test
```
