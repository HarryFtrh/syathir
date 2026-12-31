# One-Module Migration Playbook (Strangler Fig)

[English](#english) · [Bahasa Indonesia](#bahasa-indonesia)

---

## English

You do **not** need a big-bang rewrite to adopt **Syathir**. Start by moving **one bounded write path** with a stable data contract (such as an `inventory` stock adjustment module) behind your existing reverse proxy.

> Every code snippet and CLI command below is compiled and verified by `crates/syathir/tests/docs_examples_verified.rs` and `crates/syathir-cli/src/cli/tests.rs`.

### Step 1 — Isolate the Module Contract & Route Prefix

Route the target prefix (`/api/v1/inventory/*`) at your edge/reverse proxy (Caddy/Nginx/ALB) to Syathir while keeping all other routes on your existing service. Expose the module through `Module` and `RouteGroup`:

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

### Step 2 — Wire Tenant Isolation, Fencing Lock, Outbox & Approval

1. **Tenant Isolation (`ScopedDb`):** Run tenant-scoped queries inside `ScopedDb::transaction(...)` so active isolation scopes are locked on `ScopedTx` and bound to PostgreSQL `SET LOCAL app.current_<scope>_id` for RLS.
2. **Fencing Lock + Atomic Outbox (`DistributedLock` + `DatabaseOutbox`):** Guard concurrent SKU mutations with `DistributedLock::with_lease(...)`, and write the ledger mutation + domain event (`stock.movement.posted`) inside the **same database transaction** via `DatabaseOutbox::record_in_tx(&tx, ...)`.
3. **Multi-Level Sign-Off (`ApprovalChain`):** Enforce unique approver quorums and rejection short-circuiting with `ApprovalChain::decide(...)`.

```rust
use std::time::Duration;
use syathir::prelude::*;
use syathir::DistributedLock;

pub async fn post_stock_movement(
    db: &Db,
    lock: &DistributedLock,
    outbox: &DatabaseOutbox,
    tenant_id: i64,
    sku: &str,
    delta: i64,
) -> syathir::Result<String> {
    let lock_key = format!("stock:{tenant_id}:{sku}");
    lock.with_lease(&lock_key, Duration::from_secs(10), |_fencing_token| async move {
        let tx = db.begin().await?;
        // 1. Apply the ledger mutation via typed QueryBuilder inside `tx` (zero raw SQL)
        tx.table("stock_ledger")
            .insert(&[
                ("tenant_id", tenant_id.into_param()),
                ("sku", sku.to_string().into_param()),
                ("delta", delta.into_param()),
            ])
            .await?;
        // 2. Record the domain event atomically in the same transaction
        let event_id = outbox
            .record_in_tx(
                &tx,
                "stock.movement.posted",
                &serde_json::json!({ "tenant_id": tenant_id, "sku": sku, "delta": delta }),
            )
            .await?;
        tx.commit().await?;
        Ok(event_id)
    })
    .await
}
```

### Step 3 — Enforce Static Boundaries & Security Checks in CI

```bash
syathir check    # Fails CI on static cross-module Rust imports or SQL ownership violations
syathir doctor   # Audits environment, DB/Redis/search connectivity, security hygiene & CVEs
```

### Step 4 — Controlled Canary Cutover & Optional gRPC Extraction

- **Single source of writes during canary:** Route a pilot tenant or warehouse exclusively to Syathir at the reverse proxy (avoid uncoordinated dual-writes to the same ledger rows to prevent double-deduction). Keep an instant proxy rollback route active during the canary window.
- **Verify on target hardware:** Run your own staging soak test and compare error rate (`5xx`), `p95`/`p99` latency, and RSS against your service SLO before expanding traffic:

```bash
SOAK_DURATION_SECS=1800 cargo test --release -p syathir --features "full,testing" \
  --test prod_soak_sustain -- --test-threads=1 --nocapture
```

- **Optional independent extraction:** When the module later requires independent deployment or scaling, extract it with:

```bash
syathir split module inventory --grpc
```

### Verification Checklist Before Full Cutover

- `syathir check` passes in CI (`0` static module-boundary violations).
- `syathir doctor` passes with no unacknowledged security or advisory failures.
- Ledger reconciliation on the pilot tenant confirms `0` balance discrepancies before expanding traffic, with edge-proxy rollback verified.
- Measured `5xx` rate, `p95`/`p99` latency, and RSS stay within your target SLO on production-like hardware.

---

## Bahasa Indonesia

Kamu **tidak perlu** *rewrite* seluruh sistem sekaligus untuk mulai memakai **Syathir**. Mulai dengan memindahkan **1 *write path* terisolasi** yang kontrak datanya sudah stabil (seperti modul `inventory` untuk mutasi stok & *approval*) di belakang reverse proxy yang sudah ada.

> Seluruh potongan kode dan perintah CLI di bawah ini dikompilasi dan diuji langsung oleh `crates/syathir/tests/docs_examples_verified.rs` dan `crates/syathir-cli/src/cli/tests.rs`.

### Langkah 1 — Isolasi Kontrak Modul & Prefix Route

Arahkan prefix target (`/api/v1/inventory/*`) di *edge/reverse proxy* (Caddy/Nginx/ALB) ke Syathir sambil mempertahankan seluruh rute lain tetap di layanan lama. Bungkus rute modul memakai `Module` dan `RouteGroup` seperti kode pada bagian English di atas.

### Langkah 2 — Pasang Isolasi Tenant, Fencing Lock, Outbox & Approval

1. **Isolasi Tenant (`ScopedDb`):** Jalankan query bertenant lewat `ScopedDb::transaction(...)` agar seluruh *scope* isolasi terkunci di `ScopedTx` dan terikat ke PostgreSQL `SET LOCAL app.current_<scope>_id` untuk RLS.
2. **Fencing Lock + Outbox Atomik (`DistributedLock` + `DatabaseOutbox`):** Lindungi mutasi saldo SKU yang konkuren dengan `DistributedLock::with_lease(...)`, lalu tulis mutasi ledger + event domain (`stock.movement.posted`) di **transaksi database yang sama** lewat `DatabaseOutbox::record_in_tx(&tx, ...)`.
3. **Approval Multi-Level (`ApprovalChain`):** Tegakkan kuorum approver unik dan *short-circuit* penolakan lewat `ApprovalChain::decide(...)`.

### Langkah 3 — Tegakkan Batas Modul & Audit Keamanan di CI

```bash
syathir check    # Gagal di CI jika ada import lintas-modul statis atau pelanggaran kepemilikan SQL
syathir doctor   # Audit environment, koneksi DB/Redis/search, security hygiene & CVE
```

### Langkah 4 — *Cutover* Bertahap yang Aman & Ekstraksi gRPC Opsional

- **Satu penulis (*single writer*) saat canary:** Arahkan tenant atau gudang uji secara eksklusif ke Syathir di reverse proxy (hindari *dual-write* tanpa koordinasi ke baris ledger yang sama agar tidak terjadi *double-deduct*). Pertahankan jalur *rollback* instan di proxy selama masa canary.
- **Uji di hardware target:** Jalankan soak test di staging dan pastikan `5xx`, latensi `p95`/`p99`, serta RSS memenuhi SLO layanan sebelum memperluas trafik.
- **Ekstraksi independen (opsional):** Jika modul butuh skala atau deploy terpisah, ekstrak langsung dengan:

```bash
syathir split module inventory --grpc
```

### Checklist Verifikasi Sebelum *Full Cutover*

- `syathir check` lulus di CI (`0` pelanggaran batas modul statis).
- `syathir doctor` lulus tanpa temuan konfigurasi keamanan/CVE yang belum ditangani.
- Rekonsiliasi saldo pada tenant pilot memastikan `0` selisih ledger sebelum trafik diperluas, dengan mekanisme *rollback* reverse proxy sudah diuji.
- Rasio `5xx`, latensi `p95`/`p99`, dan RSS terukur berada di dalam target SLO pada hardware setara produksi.
