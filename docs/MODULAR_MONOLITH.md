# Modular monolith → microservice (when needed)

Syathir encourages a **modular monolith** first: one codebase, one deploy, many
strictly isolated domains. Split a module into its own service **only when**
traffic, team, or failure-isolation actually demands it.

## Why this order

| Phase | What you build | Pain you avoid |
|-------|----------------|----------------|
| Day 1 | Monolith + modules (`users`, `orders`, `payments`) | Network, auth between services, distributed txs |
| Scale event | Extract *one* hot module (e.g. payments) | Rewriting the domain from scratch |
| Later | HTTP/gRPC between remaining monolith ↔ service | Big-bang “microservices from day one” |

## Rules inside the monolith

1. **One folder per module** — `src/modules/<name>/`.
2. **Public surface = `api` only** — other modules `use crate::modules::payments::api`.
3. **Internals are `pub(crate)` or private** — no reaching into `domain` / `routes` from outside.
4. **Mount via `Module`** — `App::new().module(&PaymentsModule)`.
5. **Own the routes prefix** — `/payments`, `/users`, …

```text
src/modules/payments/
  mod.rs       # PaymentsModule + Module impl
  api.rs       # ONLY cross-module exports / in-process calls
  domain.rs    # pub(crate) business logic
  routes.rs    # HTTP handlers (Axum)
```

```rust
// good — other module
use crate::modules::payments::api::charge;

// bad — reaches past the boundary
use crate::modules::payments::domain::InternalLedger;
```

Rust visibility (`pub(crate)`, private items, re-exports from `api`) is the fence.
CI / review should reject imports that skip `api`.

## CLI

```bash
syathir add module payments
syathir add module users
# …ship as one binary…

# when payments needs its own box:
syathir split module payments
```

`split` scaffolds `services/payments/` — same module code, own `main`, own port.
Replace in-process `api::charge` with an HTTP/gRPC client when you cut over.

## Split checklist

1. Run `syathir split module <name>`.
2. Move or path-depend the module crate into `services/<name>`.
3. Keep the **same** `api` shapes as the service’s public HTTP/gRPC contract.
4. In the monolith, swap `api` calls for a thin client behind the same function names
   (facade) so callers barely change.
5. Deploy service + leave other modules in the monolith.

## Framework Crates vs Application Modules

Penting untuk membedakan dua lapisan ini:
- **Framework Crates** (`syathir-core`, `syathir-http`, `syathir-auth`, `syathir-orm`, dsb.) adalah **unit kode & kompilasi** penyedia infrastruktur.
- **Application Modules** (`users`, `orders`, `payments`, `catalog`) adalah **bounded contexts / domain bisnis** aplikasi.

Keduanya bertemu di *Application Composition Root* (`main.rs`) dan dikompilasi menjadi **satu executable binary (single process)**.

```text
                         ┌──────────────────┐
                         │   syathir facade  │
                         └────────┬─────────┘
                                  │
             ┌────────────────────┼────────────────────┐
             │                    │                    │
        syathir-http         syathir-auth         syathir-orm
             │                    │                    │
             └────────────────────┼────────────────────┘
                                  │
                         ┌────────▼────────┐
                         │   syathir-core  │
                         │ Container       │
                         │ Config          │
                         │ Events          │
                         │ Context         │
                         └────────┬────────┘
                                  │
                    APPLICATION / MODULAR MONOLITH
                                  │
             ┌────────────────────┼────────────────────┐
             │                    │                    │
        UsersModule          OrdersModule       PaymentsModule
             │                    │                    │
             └────────────────────┼────────────────────┘
                                  │
                              PostgreSQL
                                  │
                         ┌────────▼────────┐
                         │   my-app        │
                         │ 1 process       │
                         │ 1 binary        │
                         └─────────────────┘
```

## Pola Komunikasi Antar Modul: Kontrak vs Event

Jangan paksakan seluruh komunikasi antar-modul melalui `EventBus`. Gunakan mekanisme yang tepat sesuai sifat interaksinya:

1. **Synchronous Query/Command (Direct Contract via `api.rs`)**:
   - Jika modul butuh jawaban seketika (request-response in-process), panggil fungsi publik di `api.rs` atau via trait contract.
   - Contoh: Modul `orders` membutuhkan harga produk saat checkout:
     ```text
     Orders ──[ synchronous query / contract ]──> Catalog::api::get_price(product_id)
     ```
   - Hindari memaksakan EventBus untuk query sinkron karena akan menciptakan kompleksitas artifisial (stateful waiting/callbacks).

2. **Asynchronous Domain Events (Decoupled via `EventBus`)**:
   - Cocok untuk kejadian yang sudah terjadi (*past-tense fact*) di mana modul pemancar tidak peduli siapa atau kapan listener merespons.
   - Contoh: `OrderCreated`, `PaymentCompleted`, `UserRegistered`.
     ```text
     Orders ──[ dispatch event ]──> EventBus ──> PaymentsListener
                                             └──> InventoryListener
                                             └──> NotificationListener
     ```

## Boundary Protection & Kompilasi Inkremental

1. **Circular Dependency**:
   - Cargo/Rust secara tegas mencegah circular dependency antar-crate secara mekanis (`A -> B -> A`).
   - Namun, **boundary arsitektur aplikasi** tetap harus dijaga: jangan buat *shared mega-service* atau global mutable state yang membuat modul saling terikat secara konseptual.
2. **Kompilasi Inkremental**:
   - Pemisahan multi-crate membantu Rust membatasi kompilasi ulang pada modul yang terdampak sesuai *Directed Acyclic Graph* (DAG).
   - Jaga `syathir-core` tetap ramping agar perubahan fondasi tidak memaksa recompilation besar-besaran di seluruh workspace.

## 6 Aturan Emas Arsitektur Syathir

1. **Dependency Direction**: Aliran dependensi selalu dari modul aplikasi -> facade / core, bukan sebaliknya.
2. **Module Boundary**: Folder `src/modules/<name>/domain` dan `routes` bersifat privat (`pub(crate)`). Hanya `api.rs` yang boleh diakses dari luar modul.
3. **Public API Antar-Modul**: Definisikan interface/contract yang jelas dan minimal antar modul.
4. **Lean Core**: `syathir-core` hanya berisi primitif bersama (`Container`, `EventBus`, `Config`, `Context`), bukan tempat menumpuk utilitas domain acak.
5. **EventBus Pragmatis**: Gunakan EventBus murni untuk domain events; gunakan direct contract calls untuk query/command sinkron.
6. **Zero Shared Mutable State**: Hindari global state yang menjerat modul dalam *hidden coupling*.

Precision in motion: bangun cepat sebagai satu aplikasi monolitik modular, dan ekstrak ke service terpisah hanya ketika kebutuhan bisnis dan beban trafik benar-benar menuntutnya.

