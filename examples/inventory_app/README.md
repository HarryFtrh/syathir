# `inventory_app` — Fullstack Syathir Modular Monolith Example (Rust + Vue 3 Inertia)

Scaffolded **100% through the `syathir` CLI** (`syathir new` + `syathir schema generate --inertia --modular`), including:

- **Backend bounded modules** (`src/modules/inventory_item/`, `src/modules/order/`) with `AuthUser` RBAC, `ScopedDb` tenant isolation, `FormReq` validation, and auto-indexed `@scope(tenant)` migrations in `db/migrations/`.
- **Vue 3 + Inertia frontend pages** (`web/pages/InventoryItem/{Index,Show,Form}.vue`, `web/pages/Order/{Index,Show,Form}.vue`, `web/pages/Auth/Login.vue`, `web/pages/Dashboard.vue`, `web/components/VDataTable.vue`, `VModal.vue`, `web/directives/can.js`) and **TypeScript types** (`web/types/inventory_item.ts`, `web/types/order.ts`).

## Exact CLI Workflow

```bash
# 1. Scaffold fullstack Vue 3 + Inertia modular monolith
syathir new inventory_app

# 2. Define models & tenant scope in schema.syathir, then generate Rust modules + SQL migrations + Vue pages + TS types
cd inventory_app
syathir schema generate --dialect sqlite --inertia --modular

# 3. Verify architecture, schema, SQL drift, and validated extractors
syathir check

# 4. Run integration tests (migrations + CRUD + RBAC + ScopedDb tenant isolation)
cargo test

# 5. Build frontend & run server
npm install && npm run build
cargo run

# 6. Extract a module into a standalone gRPC service when needed
syathir split module inventory_item --grpc
```
