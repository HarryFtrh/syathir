# Modular Monolith & Microservices / Arsitektur Monolit Modular & Microservice

<p align="center">
  <strong>From Monolith to Microservices: Clean domain boundaries first, distributed extraction when needed.</strong><br>
  <em>Dari Monolit ke Microservice: Batasan domain yang terisolasi sejak awal, ekstraksi terdistribusi saat dibutuhkan.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. Philosophy: Modular Monolith First
Syathir advocates for a **Modular Monolith First** architecture: a single codebase, a single deployment binary, and multiple strictly isolated domain modules (*bounded contexts*). An application should only be partitioned into standalone microservices **when** team velocity, dedicated scaling requirements, or hardware isolation genuinely necessitate it.

```text
                        Syathir Application (1 Process)
                                      │
           ┌──────────────────────────┼──────────────────────────┐
           ▼                          ▼                          ▼
      UsersModule                OrdersModule              PaymentsModule
   (Bounded Context)          (Bounded Context)          (Bounded Context)
           │                          │                          │
           └──────────────────────────┼──────────────────────────┘
                                      ▼
                            PostgreSQL 17 Database
```

### 2. The Evolutionary Timeline

| Phase | What You Build | Complexity Avoided |
|---|---|---|
| **Day 1 to Scale** | Modular Monolith (`users`, `orders`, `payments`) | Zero network latency, no distributed transactions, unified auth |
| **Growth Event** | Extract *one* hot module (e.g., `payments`) | Domain logic is already isolated, no rewrites needed |
| **Enterprise** | HTTP / gRPC communication between services | Avoided premature distributed systems overhead from day one |

### 3. Strict Module Boundaries
1. **One Folder Per Module**: `src/modules/<name>/`.
2. **Public API Contract**: Cross-module communication is **only** permitted via `crate::modules::<name>::api`.
3. **Internal Privacy**: Internal files (`domain.rs`, `routes.rs`) are private or `pub(crate)`. Never import internals across modules.
4. **Lifecycle Hooks**: Every module mounts through the `Module` trait: `App::new().module(&PaymentsModule)`.
5. **Route Prefix Ownership**: Each module controls its route prefix (e.g., `/users`, `/orders`, `/payments`).

```text
src/modules/payments/
  mod.rs       # PaymentsModule definition & lifecycle hooks
  api.rs       # ONLY permitted public contract functions
  domain.rs    # pub(crate) business logic & persistence
  routes.rs    # HTTP handlers & Axum router
```

```rust
// CORRECT: Interacting through the public API contract
use crate::modules::payments::api::charge;

// FORBIDDEN: Breaching domain boundary
use crate::modules::payments::domain::InternalLedger;
```

### 4. Communication Patterns: Contracts vs Events
- **Synchronous Commands & Queries (via `api.rs`)**:
  When module A needs an immediate in-process response from module B, invoke public functions defined in `api.rs`. Latency is $< 1\ \mu\text{s}$ with zero serialization overhead.
  ```text
  Orders ──[ synchronous contract call ]──> Catalog::api::get_price(product_id)
  ```
- **Asynchronous Domain Events (via `EventBus`)**:
  When an action has occurred (*past-tense event*) and downstream modules should react independently without tight coupling:
  ```text
  Orders ──[ dispatch OrderPaid ]──> EventBus ──> PaymentsListener
                                              └──> InventoryListener
                                              └──> NotificationListener
  ```

### 5. Extracting to Microservices (`syathir split`)
When a module requires independent scaling or a dedicated deployment pipeline:
```bash
syathir split module payments
```
This command scaffolds `services/payments/` with its own `main.rs` binary, while preserving the identical domain logic. Replace in-process `api::charge` calls in the monolith with a lightweight HTTP/gRPC client behind the exact same function signature.

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Filosofi: Modular Monolith First
Syathir menganut pendekatan **Modular Monolith First**: satu basis kode (*codebase*), satu file binary deployment, dan modul-modul domain yang terisolasi ketat (*bounded contexts*). Aplikasi sebaiknya baru dipecah menjadi microservice terpisah **hanya jika** beban trafik, pembagian tim rekayasa, atau kebutuhan isolasi kegagalan benar-benar menuntutnya.

```text
                        Aplikasi Syathir (1 Proses)
                                      │
           ┌──────────────────────────┼──────────────────────────┐
           ▼                          ▼                          ▼
      UsersModule                OrdersModule              PaymentsModule
   (Bounded Context)          (Bounded Context)          (Bounded Context)
           │                          │                          │
           └──────────────────────────┼──────────────────────────┘
                                      ▼
                            Database PostgreSQL 17
```

### 2. Alur Evolusi Arsitektur

| Fase | Yang Anda Bangun | Kerumitan yang Dihindari |
|---|---|---|
| **Awal Hingga Skala Besar** | Monolit Modular (`users`, `orders`, `payments`) | Tanpa latensi jaringan, tanpa transaksi terdistribusi, auth tunggal |
| **Kebutuhan Khusus** | Ekstrak *satu* modul dengan beban tinggi (misal `payments`) | Logika domain sudah terisolasi, tidak perlu penulisan ulang |
| **Skala Enterprise** | Komunikasi HTTP / gRPC antar-service | Menghindari jebakan arsitektur microservice prematur sejak hari pertama |

### 3. Batasan Modul yang Ketat
1. **Satu Folder per Modul**: `src/modules/<name>/`.
2. **Kontrak Publik `api.rs`**: Komunikasi antar modul **hanya** diizinkan melalui `crate::modules::<name>::api`.
3. **Privasi Internal**: File internal (`domain.rs`, `routes.rs`) bersifat privat atau `pub(crate)`. Dilarang mengimpor internal modul lain secara langsung.
4. **Siklus Hidup Modul**: Setiap modul dipasang melalui trait `Module`: `App::new().module(&PaymentsModule)`.
5. **Kepemilikan Prefix Rute**: Setiap modul mengelola prefix URL masing-masing (misal `/users`, `/orders`, `/payments`).

```text
src/modules/payments/
  mod.rs       # Definisi PaymentsModule & implementasi siklus hidup
  api.rs       # SATU-SATUNYA fungsi kontrak publik yang diekspos
  domain.rs    # pub(crate) logika bisnis internal & persistensi data
  routes.rs    # Handler HTTP & router Axum
```

```rust
// BENAR: Memanggil fungsi melalui kontrak publik api.rs
use crate::modules::payments::api::charge;

// DILARANG: Menembus batasan privat modul lain
use crate::modules::payments::domain::InternalLedger;
```

### 4. Pola Komunikasi: Kontrak Langsung vs Domain Event
- **Query & Command Sinkron (via `api.rs`)**:
  Gunakan fungsi publik pada `api.rs` bila modul pemanggil membutuhkan respon seketika di dalam memori. Latensi sub-mikrodetik ($< 1\ \mu\text{s}$) tanpa beban serialisasi jaringan.
  ```text
  Orders ──[ pemanggilan kontrak sinkron ]──> Catalog::api::get_price(product_id)
  ```
- **Domain Event Asynchronous (via `EventBus`)**:
  Gunakan `EventBus` bila suatu peristiwa telah terjadi (*past-tense*) dan modul lain perlu bereaksi secara independen tanpa keterikatan erat (*decoupled*):
  ```text
  Orders ──[ kirim OrderPaid ]──> EventBus ──> PaymentsListener
                                          └──> InventoryListener
                                          └──> NotificationListener
  ```

### 5. Ekstraksi Menjadi Microservice (`syathir split`)
Saat modul membutuhkan penskalaan horizontal independen atau server khusus:
```bash
syathir split module payments
```
Perintah ini akan membuat folder `services/payments/` lengkap dengan executable `main.rs` mandiri tanpa mengubah logika domain aslinya. Di sisi monolit, fungsi `api::charge` cukup digantikan dengan klien HTTP/gRPC tipis dengan nama fungsi yang sama persis sehingga modul lain tidak terpengaruh.
