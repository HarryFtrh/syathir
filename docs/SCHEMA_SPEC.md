# Syathir Schema Specification / Spesifikasi Skema Syathir

<p align="center">
  <strong>The Single Source of Truth for Schema Definition, DTO Contracts, and Code Generation.</strong><br>
  <em>Sumber Kebenaran Tunggal (Single Source of Truth) untuk Definisi Skema, Kontrak DTO, dan Codegen.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. Overview & Single Source of Truth
The `.syathir` schema definition file serves as the definitive Single Source of Truth across the entire stack:
1. **Database DDL Migrations**: Generates reversible SQL migrations for PostgreSQL and SQLite.
2. **Domain Models**: Generates strongly-typed SeaORM models implementing `syathir::orm::Model`.
3. **HTTP Input DTOs**: Generates split `Create<Model>Request` and `Update<Model>Request` structs implementing `FormRequest`.
4. **API Resources**: Generates JSON API serialization transformers implementing `Resource`.
5. **Frontend Pages**: Generates responsive Vue 3 Inertia.js components.

### 2. DSL Attributes & Directives

#### 2.1 Database Constraints
- `@primary`: Declares the primary key of the model (exactly one primary key per model).
- `@autoincrement`: Configures auto-incrementing identity (`BIGSERIAL` in Postgres, `AUTOINCREMENT` in SQLite).
- `@unique`: Applies a column-level `UNIQUE` constraint.
- `@index`: Creates a single-column database index.
- `@references(Model.field [, on_delete="cascade|set_null|restrict"])`: Defines a Foreign Key constraint.

#### 2.2 Validation Constraints
- `@min(val)`: Value range or minimum length validation.
- `@max(val)`: Maximum value or length validation.
- `@email`: RFC-compliant email address format validation.

#### 2.3 Value Defaults
- `@default(value)`: Sets column-level default value in database DDL (`0`, `19.99`, `"active"`, `true`, `now`, `null`).

### 3. Code Generation Contracts

#### Split Request DTOs
- **`Create<Model>Request`**: Enforces strict presence of required fields (`pub name: String`). Primary keys and timestamps are excluded.
- **`Update<Model>Request`**: Wraps modifiable fields in `Option<T>` (`pub name: Option<String>`) to support partial PATCH operations seamlessly.

#### CLI Commands
```bash
# Verify schema syntax and semantic integrity:
syathir schema check

# Compile schema into models, requests, resources, and migrations:
syathir schema generate --dialect postgres

# Shortcut alias:
syathir generate
```

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Gambaran Umum & Single Source of Truth
File skema `.syathir` berfungsi sebagai Sumber Kebenaran Tunggal (*Single Source of Truth*) di seluruh lapisan aplikasi:
1. **Migrasi Database DDL**: Menghasilkan file migrasi SQL yang dapat di-rollback (*reversible*) untuk PostgreSQL dan SQLite.
2. **Model Domain**: Menghasilkan model SeaORM bertipe aman yang mengimplementasikan `syathir::orm::Model`.
3. **DTO Input HTTP**: Menghasilkan struct terpisah `Create<Model>Request` dan `Update<Model>Request` yang mengimplementasikan `FormRequest`.
4. **API Resource**: Menghasilkan transformer serialisasi respons JSON yang mengimplementasikan `Resource`.
5. **Halaman Frontend**: Menghasilkan komponen halaman Vue 3 Inertia.js yang responsif.

### 2. Atribut & Direktif DSL

#### 2.1 Konstrain Database
- `@primary`: Menetapkan primary key model (tepat satu primary key per model).
- `@autoincrement`: Mengonfigurasi identitas auto-increment (`BIGSERIAL` di Postgres, `AUTOINCREMENT` di SQLite).
- `@unique`: Menambahkan konstrain `UNIQUE` pada kolom database.
- `@index`: Membuat indeks kolom database.
- `@references(Model.field [, on_delete="cascade|set_null|restrict"])`: Mendefinisikan relasi Foreign Key.

#### 2.2 Aturan Validasi
- `@min(val)`: Validasi nilai minimum atau panjang karakter minimum.
- `@max(val)`: Validasi nilai maksimum atau panjang karakter maksimum.
- `@email`: Validasi format alamat email standar.

#### 2.3 Nilai Default
- `@default(value)`: Menetapkan nilai default kolom di DDL database (`0`, `19.99`, `"active"`, `true`, `now`, `null`).

### 3. Kontrak Pembuatan Kode (Codegen)

#### Pemisahan DTO Request (Create vs Update)
- **`Create<Model>Request`**: Menegakkan keberadaan field wajib (`pub name: String`). Primary key dan timestamp otomatis diabaikan dari payload input.
- **`Update<Model>Request`**: Membungkus setiap field yang dapat diubah ke dalam `Option<T>` (`pub name: Option<String>`) untuk mendukung request HTTP PATCH secara parsial.

#### Perintah CLI
```bash
# Validasi sintaks dan integritas semantik skema:
syathir schema check

# Kompilasi skema menjadi model, DTO request, resource, dan migrasi:
syathir schema generate --dialect postgres

# Perintah pintas:
syathir generate
```
