# One-Module Migration Playbook: `inventory` (Strangler Fig)

[English](#english) · [Bahasa Indonesia](#bahasa-indonesia)

---

## English

You do **not** need a big-bang rewrite to adopt **Syathir**. Start with **one bounded, high-value module**—for example, **Inventory / Stock Movement & Adjustment Approval**—where data contracts are stable and race conditions or tenant isolation actually hurt today.

### Step 1 — Freeze the Contract & Isolate the Write Path

- **From Laravel:** Keep existing routes behind your edge/reverse proxy (Caddy/Nginx/ALB) and route `/api/v1/inventory/*` to Syathir using the **Strangler Fig** pattern. Move stock mutation validation, `Idempotency-Key` handling, and adjustment approval rules into `src/modules/inventory/`.
- **From raw Axum:** Wrap scattered handlers and repositories into a single `Module` exposing an explicit `Contract<T>` (in `api.rs`) so no other module can import internal tables or models directly.

```rust
use syathir::prelude::*;

pub struct InventoryModule;

impl Module for InventoryModule {
    fn name(&self) -> &'static str {
        "inventory"
    }

    fn routes(&self) -> Router {
        RouteGroup::prefix("/api/v1/inventory")
            .post("/adjustments", create_adjustment)
            .post("/adjustments/{id}/approve", approve_adjustment)
            .into_router()
    }
}
```

### Step 2 — Wire Multi-Tenant Guardrails, Fencing Locks & Outbox

1. **Tenant Isolation:** Query through `ScopedDb` (aligned with PostgreSQL RLS on `tenant_id`) instead of an unscoped pool.
2. **Atomic Mutation + Event:** Write the stock ledger entry and domain event (`stock.movement.posted`) in the **same PostgreSQL transaction** via `DatabaseOutbox` (optional ClickHouse analytics sink via `--features clickhouse`).
3. **Race & Approval Guardrails:** Guard critical SKU balance sections with fencing-token `DistributedLock::with_lease(...)`, and drive multi-level stock adjustment sign-off with `StateMachine` + `ApprovalChain`.

```rust
// Inside the inventory service:
lock.with_lease(&format!("stock:{tenant_id}:{sku}"), Duration::from_secs(10), |_token| async {
    let tx = scoped_db.begin().await?;
    // 1. Update stock ledger row with FOR UPDATE
    // 2. Record domain event atomically in the same transaction
    outbox.record_in_tx(&tx, "stock.movement.posted", &event_payload).await?;
    tx.commit().await?;
    Ok(())
}).await?;
```

### Step 3 — Enforce Boundaries & Security in CI

```bash
syathir check    # Fails CI on illegal cross-module imports or SQL ownership violations
syathir doctor   # Audits production config hardening and Cargo.lock CVEs
```

### Step 4 — Gradual Cutover, Parity Check & Optional Extraction

- Route **5–10% canary traffic** (e.g., an internal tenant or pilot warehouse) to Syathir while comparing final stock balances, audit trails, and `p95`/`p99` latency against the legacy service.
- If `inventory` later needs independent scaling or a dedicated team, extract it cleanly without rewriting domain logic:

```bash
syathir split module inventory --grpc
```

### Acceptance Criteria ("Done")

- **0 ledger/balance regressions** during shadow/parity testing.
- **0 module boundary violations** in `syathir check`.
- **Measured latency & resource improvement** (RSS, `p95`/`p99`, lock contention, queue pop latency) over the legacy baseline.

---

## Bahasa Indonesia

Kamu **tidak perlu** *rewrite* seluruh aplikasi sekaligus untuk mulai memakai **Syathir**. Mulai dari **1 modul berbatas jelas**—misalnya **Inventory (mutasi stok & approval stock adjustment)**—yang kontrak datanya sudah stabil dan paling rawan *race condition* atau kebocoran tenant.

### Langkah 1 — Bekukan Kontrak & Pisahkan *Write Path*

- **Dari Laravel:** Pertahankan rute lama di *edge/proxy* (Caddy/Nginx/ALB) dengan pola **Strangler Fig** dan arahkan prefix `/api/v1/inventory/*` ke Syathir. Pindahkan validasi mutasi stok, `Idempotency-Key`, dan aturan *approval* ke `src/modules/inventory/`.
- **Dari Axum polos:** Bungkus *handler* dan *repository* `inventory` yang tadinya tersebar menjadi satu `Module` dengan `Contract<T>` eksplisit (`api.rs`) supaya modul lain tidak mengimpor tabel internalnya secara langsung.

### Langkah 2 — Pasang Guardrail Multi-Tenant, Fencing Lock & Outbox

- Arahkan akses PostgreSQL modul ke `ScopedDb` yang selaras dengan PostgreSQL RLS (`tenant_id`), bukan *raw pool* tanpa konteks tenant.
- Tulis mutasi stok + domain event (`stock.movement.posted`) di **transaksi yang sama** lewat `DatabaseOutbox` (bisa langsung di-sink ke ClickHouse lewat worker atau feature opt-in `clickhouse`).
- Pasang `StateMachine` / `ApprovalChain` untuk *stock adjustment* multi-level dan `DistributedLock::with_lease` (dengan *fencing token*) pada *critical section* saldo SKU yang rawan *race*.

### Langkah 3 — Audit Batas Modul & Keamanan di CI

```bash
syathir check    # Gagal otomatis di CI jika ada cross-module import ilegal atau pelanggaran kepemilikan SQL
syathir doctor   # Audit hardening konfigurasi produksi & CVE Cargo.lock
```

### Langkah 4 — *Cutover* Bertahap, *Parity Check* & Ekstraksi Opsional

- Jalankan *shadow/canary* pada sebagian kecil *traffic* (mis. 5–10% tenant internal atau gudang uji) sambil membandingkan saldo akhir stok, *audit log*, dan *p95/p99 latency* terhadap sistem lama.
- Jika modul `inventory` suatu saat butuh isolasi tim atau skala independen, ekstrak langsung tanpa *rewrite*:

```bash
syathir split module inventory --grpc
```

### Kriteria "Berhasil"

- **0 regresi saldo/ledger** selama *parity test*.
- **0 pelanggaran batas modul** di `syathir check`.
- **Biaya & *tail latency* terukur** (RSS, `p95`/`p99`, *queue pop*, *lock contention*) membaik dibanding *baseline* Laravel/Axum sebelumnya.
