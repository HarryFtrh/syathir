# Syathir Documentation

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### Documentation Map

| Document | Purpose |
|----------|---------|
| **[GUIDE.md](GUIDE.md)** | Start here — Complete framework walkthrough and standard happy path |
| **[CONVENTIONS.md](CONVENTIONS.md)** | Directory layout, FormRequest validation, and coding standards |
| **[ARCHITECTURE.md](ARCHITECTURE.md)** | Core architectural paradigms, in-depth comparison, and bounded contexts |
| **[MODULAR_MONOLITH.md](MODULAR_MONOLITH.md)** | Modular monolith philosophy and incremental service extraction (`syathir split`) |
| **[DATABASE.md](DATABASE.md)** | Database drivers (PostgreSQL, SQLite, MySQL) and connection management |
| **[SYATHIR_SPEC.md](SYATHIR_SPEC.md)** | Schema DSL syntax, compiler pipeline, error codes, and Fail-Closed RLS |
| **[SCHEMA_SPEC.md](SCHEMA_SPEC.md)** | Single Source of Truth schema rules, primitive types, and code generation contracts |
| **[ZERO_DOWNTIME.md](ZERO_DOWNTIME.md)** | Zero-downtime deployment guide: Docker Compose, Caddy reverse proxy, and Kubernetes |

Reference application: `examples/shop` (Users · Orders · Payments).

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### Peta Dokumentasi

| Dokumen | Tujuan / Deskripsi |
|---------|---------------------|
| **[GUIDE.md](GUIDE.md)** | Mulai di sini — Panduan lengkap framework dan alur kerja standar (*happy path*) |
| **[CONVENTIONS.md](CONVENTIONS.md)** | Tata letak direktori, validasi FormRequest, dan standar penulisan kode |
| **[ARCHITECTURE.md](ARCHITECTURE.md)** | Paradigma arsitektur inti, perbandingan mendalam, dan batasan konteks domain |
| **[MODULAR_MONOLITH.md](MODULAR_MONOLITH.md)** | Filosofi monolit modular dan ekstraksi service secara bertahap (`syathir split`) |
| **[DATABASE.md](DATABASE.md)** | Driver database (PostgreSQL, SQLite, MySQL) dan manajemen koneksi pool |
| **[SYATHIR_SPEC.md](SYATHIR_SPEC.md)** | Sintaks Schema DSL, pipeline compiler, kode diagnostik error, dan Fail-Closed RLS |
| **[SCHEMA_SPEC.md](SCHEMA_SPEC.md)** | Aturan Single Source of Truth, pemetaan tipe primitif, dan kontrak codegen |
| **[ZERO_DOWNTIME.md](ZERO_DOWNTIME.md)** | Panduan deployment tanpa downtime: Docker Compose, Caddy reverse proxy, dan Kubernetes |

Aplikasi referensi: `examples/shop` (Users · Orders · Payments).
