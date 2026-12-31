# `inventory_app` — Runnable Syathir Modular Monolith Example

A minimal, runnable two-module Syathir application (`inventory` + `orders`) demonstrating:

- **Vertical-slice modules** (`src/modules/inventory/`, `src/modules/orders/`) enforced by `syathir check`.
- **Cross-module contract boundary**: `orders` only calls `crate::modules::inventory::api::reserve_stock` (never `inventory::models` or `inventory::services`).
- **Fencing lock + Transactional Outbox**: stock mutations run inside `DistributedLock::with_lease` + `Db::begin` + `DatabaseOutbox::record_in_tx`.
- **Multi-level approval quorum**: manual write-downs of 100+ units require 2 distinct `warehouse_mgr` approvals via `ApprovalChain`.
- **Fail-fast schema verification**: `InventoryItem::verify_schema(&db)` and `Order::verify_schema(&db)` run at startup.
- **Zero-setup local run** using SQLite by default, plus `docker-compose.yml` for PostgreSQL 17 + Redis 7.

## Run Locally (Zero External Dependencies)

```bash
cargo run -p inventory_app
```

In another terminal:

```bash
# 1. Create an inventory item for tenant 1
curl -s -X POST http://127.0.0.1:3000/api/v1/inventory/items \
  -H 'Content-Type: application/json' \
  -H 'X-Tenant-Id: 1' \
  -d '{"sku":"SKU-100","name":"Industrial Valve","initial_stock":150}'

# 2. Place an order (reserves stock via inventory::api and writes an outbox event)
curl -s -X POST http://127.0.0.1:3000/api/v1/orders \
  -H 'Content-Type: application/json' \
  -H 'X-Tenant-Id: 1' \
  -d '{"sku":"SKU-100","qty":20}'

# 3. Approve a 100-unit write-down with 2 distinct warehouse managers
curl -s -X POST http://127.0.0.1:3000/api/v1/inventory/adjustments \
  -H 'Content-Type: application/json' \
  -H 'X-Tenant-Id: 1' \
  -d '{"sku":"SKU-100","delta":-100,"reason":"damaged_pallet","approvers":["mgr-1","mgr-2"]}'
```

## Run Tests & Static Module Boundary Check

```bash
cargo test -p inventory_app
cargo run -p syathir-cli -- check --path examples/inventory_app
```
