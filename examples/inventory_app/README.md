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

## Run Tests, Schema Check, Boundary Check & gRPC Split

```bash
# 1. Run end-to-end integration tests
cargo test -p inventory_app

# 2. Validate declarative schema.syathir (scope tenant + 3 models)
cd examples/inventory_app && cargo run -p syathir-cli --bin syathir -- schema check

# 3. Verify static module boundaries, SQL drift, and ValidatedJson extractors
cargo run -p syathir-cli --bin syathir -- check --path examples/inventory_app

# 4. Extract the `inventory` module into a standalone gRPC service + .proto + monolith client.rs
# (Run on a copy or inside examples/inventory_app when ready to extract)
cd examples/inventory_app && cargo run -p syathir-cli --bin syathir -- split module inventory --grpc
```

Running `syathir split module inventory --grpc` parses `src/modules/inventory/api.rs` via `syn` AST and generates `services/inventory/proto/inventory.proto`:

```protobuf
syntax = "proto3";

package syathir.inventory.v1;

service InventoryService {
  rpc HealthCheck (HealthRequest) returns (HealthReply);
  rpc ReserveStock (ReserveStockRequest) returns (ReserveStockReply);
}

message StockReservation {
  string sku = 1;
  int64 reserved_qty = 2;
  int64 remaining_on_hand = 3;
  string outbox_event_id = 4;
}

message ReserveStockRequest {
  int64 tenant_id = 1;
  string sku = 2;
  int64 qty = 3;
}
```
