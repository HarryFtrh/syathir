# Moving One Module to Syathir (Step-by-Step Guide)

[English](#english) · [Bahasa Indonesia](#bahasa-indonesia)

---

## English

You do **not** need to rewrite your whole application to try **Syathir**. Move **one self-contained module** first (for example, `inventory_item` and `order`), and let the `syathir` CLI generate the database migrations, models, validation DTOs, repositories, and controllers from a single `schema.syathir` file.

> See the complete working, CLI-generated example in [`examples/inventory_app`](../examples/inventory_app/README.md).

### Step 1 — Create the Syathir Project via CLI

```bash
cargo install --path crates/syathir-cli
syathir new inventory_app --api
cd inventory_app
```

### Step 2 — Define Your Module Tables in `schema.syathir`

Instead of writing SQL migrations, structs, validation DTOs, and CRUD handlers by hand, declare them once in `schema.syathir`:

```text
scope tenant

model InventoryItem {
    id id @primary
    tenant_id bigint @scope(tenant)
    sku string(64)
    name string(160)
    on_hand bigint
}

model Order {
    id id @primary
    tenant_id bigint @scope(tenant)
    sku string(64)
    qty bigint
    status string(32)
}
```

### Step 3 — Generate Migrations & Modules Automatically

```bash
# Default PostgreSQL dialect (or pass --dialect sqlite for zero-setup local dev)
syathir schema generate --api --modular
```

This generates:
- SQL migrations in `db/migrations/` (no manual SQL writing needed)
- Isolated domain modules in `src/modules/inventory_item/` and `src/modules/order/` (`models.rs`, `requests.rs`, `resources.rs`, `repositories.rs`, `controllers.rs`, `contracts.rs`, `mod.rs`) with `AuthUser` RBAC, `ScopedDb` tenant isolation, and `FormReq` validation already wired
- Automatic `.modules(...)` registration in `src/main.rs`

Apply migrations and start the server:

```bash
syathir db setup
syathir dev
```

### Step 4 — Add Custom Business Rules Only Where Needed

Keep generated CRUD as-is, and only add custom domain logic where your module needs concurrency or approval rules—for example:
- **`DistributedLock::with_lease(...)`** for concurrent SKU stock updates
- **`DatabaseOutbox::from_db(&db)` + `record_in_tx(&tx, ...)`** to save data and domain events in the same database transaction
- **`ApprovalChain`** when sensitive adjustments require multiple manager approvals

All custom code still stays inside `src/modules/<domain>/`, and any cross-module call goes strictly through `contracts.rs`.

### Step 5 — Verify Before Switching Traffic

```bash
syathir schema check   # Validates schema.syathir syntax and scopes
syathir check          # Enforces module boundaries, SQL drift, and validated extractors
syathir doctor         # Checks env hygiene, DB connectivity, and Cargo.lock CVEs
cargo test             # Runs integration tests (with refresh_database + TestClient)
```

### Step 6 — Switch Traffic Safely (and Extract to gRPC Only If Needed)

- Point the module's URL prefix (for example `/inventory_items` and `/orders`) at your reverse proxy to Syathir for one pilot tenant first, keeping an instant rollback route back to the old service.
- Do **not** let both the old service and Syathir write to the same rows at the same time—each pilot tenant should have one active writer.
- If this module later outgrows the monolith, extract it into a standalone service without rewriting domain logic:

```bash
syathir split module inventory_item --grpc
```

---

## Bahasa Indonesia

Kamu **tidak perlu** menulis ulang seluruh aplikasi untuk mulai memakai **Syathir**. Pindahkan **1 modul dulu** (contohnya `inventory_item` dan `order`), lalu biarkan CLI `syathir` men-generate migrasi database, model, validasi input, repository, dan controller otomatis dari satu file `schema.syathir`.

> Lihat contoh proyek lengkap hasil generate CLI di [`examples/inventory_app`](../examples/inventory_app/README.md).

### Langkah 1 — Buat Project Lewat CLI

```bash
cargo install --path crates/syathir-cli
syathir new inventory_app --api
cd inventory_app
```

### Langkah 2 — Tulis Struktur Data di `schema.syathir`

Kamu **tidak perlu** mengetik migrasi SQL, struct model, validasi, dan endpoint CRUD satu per satu. Cukup deklarasikan di `schema.syathir` (lihat contoh di bagian English di atas).

### Langkah 3 — Generate Migrasi & Modul Otomatis

```bash
# Default PostgreSQL (atau tambah --dialect sqlite untuk jalan lokal tanpa setup DB)
syathir schema generate --api --modular
```

Perintah ini langsung menghasilkan:
- File migrasi database di `db/migrations/` (tidak perlu tulis SQL manual)
- Modul terisolasi di `src/modules/inventory_item/` dan `src/modules/order/` (`models.rs`, `requests.rs`, `resources.rs`, `repositories.rs`, `controllers.rs`, `contracts.rs`, `mod.rs`) yang sudah dilengkapi RBAC (`AuthUser`), isolasi tenant (`ScopedDb`), dan validasi input (`FormReq`)
- Registrasi `.modules(...)` otomatis di `src/main.rs`

Jalankan migrasi dan server:

```bash
syathir db setup
syathir dev
```

### Langkah 4 — Tambah Aturan Bisnis Khusus Hanya Jika Perlu

CRUD standar sudah siap pakai. Kamu tinggal menambahkan logika bisnis khusus di dalam folder modul jika dibutuhkan:
- **`DistributedLock::with_lease(...)`** untuk mencegah bentrok saat update stok bersamaan
- **`DatabaseOutbox::from_db(&db)` + `record_in_tx(&tx, ...)`** untuk menyimpan data dan event dalam 1 transaksi database yang sama
- **`ApprovalChain`** jika perubahan data sensitif butuh persetujuan lebih dari satu atasan

Semua kode tetap rapi di dalam `src/modules/<nama>/`, dan komunikasi antar-modul hanya boleh lewat `contracts.rs`.

### Langkah 5 — Verifikasi Sebelum Pindah Trafik

```bash
syathir schema check   # Cek syntax & scope di schema.syathir
syathir check          # Cek batas modul, kesesuaian tabel, dan validasi input
syathir doctor         # Cek konfigurasi .env, koneksi DB, dan CVE Cargo.lock
cargo test             # Jalankan test (pakai refresh_database + TestClient)
```

### Langkah 6 — Pindahkan Trafik Bertahap (dan Split ke gRPC Jika Nanti Butuh)

- Arahkan rute modul (misalnya `/inventory_items` dan `/orders`) di reverse proxy ke Syathir untuk 1 tenant uji coba dulu, sambil tetap menyiapkan jalur balik (*rollback*) instan ke sistem lama.
- Jangan biarkan sistem lama dan Syathir menulis ke data yang sama bersamaan — satu tenant uji cukup dilayani oleh satu penulis aktif.
- Jika suatu saat modul ini perlu dipisah jadi service sendiri, cukup jalankan:

```bash
syathir split module inventory_item --grpc
```
