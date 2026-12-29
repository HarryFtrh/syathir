> [!NOTE]
> **Penggunaan Pribadi / Personal-Use Project** — Syathir dikembangkan utamanya untuk kebutuhan produksi pribadi/internal penulis dan dibagikan secara terbuka di bawah lisensi **[MIT](../LICENSE)**.

# Syathir Language & Schema Specification / Spesifikasi Bahasa & Skema Syathir

<p align="center">
  <strong>The Single Source of Truth for Schema Definition, Compiler Pipeline, DTO Contracts, and Code Generation.</strong><br>
  <em>Sumber Kebenaran Tunggal (Single Source of Truth) untuk Definisi Skema, Pipeline Kompilator, Kontrak DTO, dan Codegen.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. Architectural Philosophy & Single Source of Truth
The `.syathir` schema definition file serves as the definitive Single Source of Truth across the entire stack:
1. **Database DDL Migrations**: Generates deterministic, reversible SQL migrations for PostgreSQL, MySQL, and SQLite.
2. **Domain Models**: Generates strongly-typed Syathir Native `#[derive(Record)]` models implementing `syathir::orm::Model`.
3. **HTTP Input DTOs**: Generates split `Create<Model>Request` and `Update<Model>Request` structs implementing `FormRequest`.
4. **API Resources**: Generates JSON API serialization transformers implementing `Resource`.
5. **Frontend Pages**: Generates responsive Inertia.js components for the project's configured frontend stack — Vue 3 (`.vue`, default), Svelte 5 (`.svelte`), or React TypeScript (`.tsx`), chosen via `syathir new <app> --frontend vue|svelte|react`.
6. **OpenAPI Specification**: Exports standards-compliant OpenAPI v3.1 schemas.

### 2. Multi-Stage Compiler Pipeline
Syathir compiles `.syathir` definitions through a structured, decoupled compiler pipeline:

```text
Source Text (.syathir)
         ↓
       Lexer (Tokens + Precise Byte Spans)
         ↓
       Parser (Grammar & Syntactic Validation)
         ↓
  Domain-Neutral Syntax AST (ast::Schema)
         ↓
  Semantic Resolver & Symbol Table (symbols.rs)
         ↓
  Semantic Validator & Type Checker (validate.rs)
         ↓
  Semantic Intermediate Representation (ir::Schema)
         ├── SQL Codegen (PostgreSQL, MySQL & SQLite Dialects: `PostgresDialect`, `MySqlDialect`, `SqliteDialect`)
         ├── Rust Codegen (Syathir Record Models, FormRequests, Resources)
         ├── Inertia Pages (Svelte 5, Vue 3 SFCs, or React TSX)
         └── OpenAPI v3.1 Specification JSON
```

### 3. Lexical Structure & Primitives
- **Whitespace**: Spaces, tabs, and newlines serve as token delimiters.
- **Comments**: Single-line comments begin with `//` and extend to the line end.
- **Strings**: Enclosed in `'...'` or `"..."` with standard escape sequence support (`\n`, `\t`, `\"`, `\\`).
- **Numbers**: Decimal integers (`42`, `-10`) and IEEE-754 floating-point numbers (`19.99`).

#### Primitive Type Mappings

| DSL Type | Syntax | SQLite Mapping | PostgreSQL Mapping | MySQL Mapping | Rust Type |
|---|---|---|---|---|---|
| `id` | `id` | `INTEGER PRIMARY KEY AUTOINCREMENT` | `BIGSERIAL PRIMARY KEY` | `BIGINT AUTO_INCREMENT PRIMARY KEY` | `i64` |
| `string` | `string` / `string(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `String` |
| `text` | `text` | `TEXT` | `TEXT` | `TEXT` | `String` |
| `int` | `int` | `INTEGER` | `BIGINT` | `INT` | `i64` |
| `bigint` | `bigint` | `INTEGER` | `BIGINT` | `BIGINT` | `i64` |
| `decimal` | `decimal(P, S)` | `DECIMAL(P, S)` | `NUMERIC(P, S)` | `DECIMAL(P, S)` | `f64` |
| `double` | `double` | `REAL` | `DOUBLE PRECISION` | `DOUBLE` | `f64` |
| `bool` | `bool` | `INTEGER` (0/1) | `BOOLEAN` | `BOOLEAN` | `bool` |
| `datetime` | `datetime` | `TEXT` (ISO-8601) | `TIMESTAMPTZ` | `DATETIME(6)` | `chrono::DateTime<chrono::Utc>` |
| `uuid` | `uuid` | `TEXT` | `UUID` | `CHAR(36)` | `syathir::orm::Uuid` |
| `json` | `json` | `TEXT` | `JSONB` | `JSON` | `serde_json::Value` |
| `bytes` | `bytes` | `BLOB` | `BYTEA` | `LONGBLOB` | `Vec<u8>` |
| Custom Enum | `[EnumName]` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` | Rust `enum` |

Appending `?` marks the field as nullable in DDL and wraps the type in `Option<T>` in Rust.

### 4. Attributes, Directives & Syntactic Sugars
- **`id` Shorthand**: Specifying `id` alone expands to `id id @primary @autoincrement`.
- **`@timestamps`**: Expands to `created_at datetime @default(now)` and `updated_at datetime @default(now)`.
- **`@soft_deletes`**: Expands to `deleted_at datetime?`.
- **`@tenant`**: Designates multi-tenant isolation. Automatically injects `tenant_id id @index` (and includes `location_id` in the RLS predicate only if a `location_id` / `@scope("location")` field is explicitly declared on the model), generating PostgreSQL Fail-Closed RLS policies:
  ```sql
  ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;
  ALTER TABLE {table} FORCE ROW LEVEL SECURITY;
  CREATE POLICY {table}_tenant_isolation_policy ON {table}
      FOR ALL USING (
          tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
          -- When `location_id` is also declared on the model:
          -- AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint
      );
  ```
- **Validation Constraints**: `@min(val)`, `@max(val)`, `@email`.
- **Database Constraints**: `@unique`, `@index`, `@references(Model.field [, on_delete="cascade|set_null|restrict"])`.
- **Composite Constraints**: `@unique(col1, col2)` and `@index(col1, col2)`.

### 5. Compiler Error Codes (`E0001` .. `E0305`)

| Code | Phase | Description |
|---|---|---|
| `E0001` | Parser | Syntax error (unexpected token, unclosed delimiter) |
| `E0002` | Lexer | Unterminated string literal |
| `E0003` | Lexer | Unexpected character or malformed lexical token |
| `E0101` | Validator | Duplicate model name in schema |
| `E0102` | Validator | Duplicate field name within model |
| `E0201` | Validator | Target model in `@references` does not exist |
| `E0202` | Validator | Target field in `@references` does not exist |
| `E0203` | Validator | Incompatible foreign key type between local and target field |
| `E0301` | Validator | Default value literal incompatible with field type |
| `E0302` | Validator | `@autoincrement` applied to non-primary or non-integer field |
| `E0303` | Validator | Multiple primary keys declared in a single model |
| `E0305` | Validator | Model is missing a `@primary` key definition |

### 6. Code Generation Contracts
- **`Create<Model>Request`**: Strictly enforces required fields (`pub name: String`). Primary keys and timestamps are omitted from input DTOs.
- **`Update<Model>Request`**: All modifiable fields wrapped in `Option<T>` (`pub name: Option<String>`) for seamless HTTP PATCH updates.

### 7. CLI Reference
```bash
# Verify schema syntax and semantic integrity:
syathir schema check

# Compile schema into migrations, models, requests, resources:
syathir schema generate --dialect postgres

# Generate unified Vue 3 + Inertia + RBAC Admin Panel for all models:
syathir schema admin

# Diff migrations, check live DB drift, export OpenAPI & TypeScript client:
syathir schema diff --dialect postgres
syathir schema drift
syathir schema export-openapi -o openapi.json
syathir schema ts -o web/api/client.ts

# Shortcut alias:
syathir generate
```

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Filosofi Arsitektur & Single Source of Truth
File definisi skema `.syathir` berfungsi sebagai Sumber Kebenaran Tunggal (*Single Source of Truth*) di seluruh lapisan:
1. **Migrasi Database DDL**: Menghasilkan migrasi SQL deterministik dan dapat di-rollback untuk PostgreSQL, MySQL, dan SQLite.
2. **Model Domain**: Menghasilkan model Syathir Native `#[derive(Record)]` bertipe aman yang mengimplementasikan `syathir::orm::Model`.
3. **DTO Input HTTP**: Menghasilkan struct terpisah `Create<Model>Request` dan `Update<Model>Request` yang mengimplementasikan `FormRequest`.
4. **API Resource**: Menghasilkan transformer serialisasi respons JSON yang mengimplementasikan `Resource`.
5. **Halaman Frontend**: Menghasilkan komponen halaman Inertia.js responsif sesuai stack frontend proyek — Vue 3 (`.vue`, default), Svelte 5 (`.svelte`), atau React TypeScript (`.tsx`), yang dipilih saat inisialisasi dengan `syathir new <app> --frontend vue|svelte|react`.
6. **Spesifikasi OpenAPI**: Mengekspor skema OpenAPI v3.1 standar industri.

### 2. Pipeline Kompilator Multi-Tahap
Syathir mengompilasi file skema `.syathir` melalui tahapan pipeline yang terstruktur dan deterministik:

```text
Teks Sumber (.syathir)
         ↓
       Lexer (Token + Byte Span Presisi)
         ↓
       Parser (Validasi Tata Bahasa & Sintaks)
         ↓
  AST Sintaks Domain-Netral (ast::Schema)
         ↓
  Resolver Semantik & Symbol Table (symbols.rs)
         ↓
  Validator Semantik & Pengecekan Tipe (validate.rs)
         ↓
  Representasi Menengah Semantik / IR (ir::Schema)
         ├── Codegen SQL (Dialek PostgreSQL, MySQL & SQLite: `PostgresDialect`, `MySqlDialect`, `SqliteDialect`)
         ├── Codegen Rust (Model Syathir Record, FormRequest, Resource DTO)
         ├── Halaman Inertia (Svelte 5, Vue 3 SFC, atau React TSX)
         └── Spesifikasi OpenAPI v3.1 JSON
```

### 3. Struktur Leksikal & Primitif
- **Whitespace**: Spasi, tabulasi, dan enter berfungsi sebagai pemisah token.
- **Komentar**: Komentar satu baris diawali dengan `//` hingga batas baris.
- **String**: Diapit tanda kutip tunggal `'...'` atau ganda `"..."` dengan dukungan escape sequence standar (`\n`, `\t`, `\"`, `\\`).
- **Angka**: Angka bulat (`42`, `-10`) dan desimal floating-point IEEE-754 (`19.99`).

#### Pemetaan Tipe Primitif

| Tipe DSL | Sintaks | Pemetaan SQLite | Pemetaan PostgreSQL | Pemetaan MySQL | Tipe Data Rust |
|---|---|---|---|---|---|
| `id` | `id` | `INTEGER PRIMARY KEY AUTOINCREMENT` | `BIGSERIAL PRIMARY KEY` | `BIGINT AUTO_INCREMENT PRIMARY KEY` | `i64` |
| `string` | `string` / `string(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `String` |
| `text` | `text` | `TEXT` | `TEXT` | `TEXT` | `String` |
| `int` | `int` | `INTEGER` | `BIGINT` | `INT` | `i64` |
| `bigint` | `bigint` | `INTEGER` | `BIGINT` | `BIGINT` | `i64` |
| `decimal` | `decimal(P, S)` | `DECIMAL(P, S)` | `NUMERIC(P, S)` | `DECIMAL(P, S)` | `f64` |
| `double` | `double` | `REAL` | `DOUBLE PRECISION` | `DOUBLE` | `f64` |
| `bool` | `bool` | `INTEGER` (0/1) | `BOOLEAN` | `BOOLEAN` | `bool` |
| `datetime` | `datetime` | `TEXT` (ISO-8601) | `TIMESTAMPTZ` | `DATETIME(6)` | `chrono::DateTime<chrono::Utc>` |
| `uuid` | `uuid` | `TEXT` | `UUID` | `CHAR(36)` | `syathir::orm::Uuid` |
| `json` | `json` | `TEXT` | `JSONB` | `JSON` | `serde_json::Value` |
| `bytes` | `bytes` | `BLOB` | `BYTEA` | `LONGBLOB` | `Vec<u8>` |
| Enum Kustom | `[EnumName]` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` | Rust `enum` |

Menambahkan tanda `?` menandai kolom sebagai nullable di DDL database dan membungkus tipe dalam `Option<T>` pada model Rust.

### 4. Atribut, Direktif & Syntactic Sugar
- **Shorthand `id`**: Menulis `id` saja dalam baris secara otomatis diekspansi menjadi `id id @primary @autoincrement`.
- **`@timestamps`**: Diekspansi menjadi `created_at datetime @default(now)` dan `updated_at datetime @default(now)`.
- **`@soft_deletes`**: Diekspansi menjadi `deleted_at datetime?`.
- **`@tenant`**: Menandai model sebagai tabel multi-tenant terisolasi. Secara otomatis menyuntikkan field `tenant_id id @index` (dan menyertakan `location_id` pada predikat RLS hanya jika field `location_id` / `@scope("location")` dideklarasikan pada model), serta menghasilkan policy Fail-Closed RLS pada PostgreSQL:
  ```sql
  ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;
  ALTER TABLE {table} FORCE ROW LEVEL SECURITY;
  CREATE POLICY {table}_tenant_isolation_policy ON {table}
      FOR ALL USING (
          tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
          -- Jika `location_id` juga dideklarasikan pada model:
          -- AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint
      );
  ```
- **Konstrain Validasi**: `@min(val)`, `@max(val)`, `@email`.
- **Konstrain Database**: `@unique`, `@index`, `@references(Model.field [, on_delete="cascade|set_null|restrict"])`.
- **Konstrain Komposit**: `@unique(col1, col2)` dan `@index(col1, col2)`.

### 5. Kode Diagnostik Kompilator (`E0001` .. `E0305`)

| Kode Error | Fase | Deskripsi |
|---|---|---|
| `E0001` | Parser | Kesalahan sintaks (token tidak diharapkan, kurung belum ditutup) |
| `E0002` | Lexer | String literal tidak ditutup dengan benar |
| `E0003` | Lexer | Karakter asing atau token leksikal tidak valid |
| `E0101` | Validator | Duplikasi nama model di dalam skema |
| `E0102` | Validator | Duplikasi nama kolom field di dalam satu model |
| `E0201` | Validator | Target model pada direktif `@references` tidak ditemukan |
| `E0202` | Validator | Target field pada direktif `@references` tidak ditemukan |
| `E0203` | Validator | Tipe foreign key tidak kompatibel dengan field target referensi |
| `E0301` | Validator | Tipe literal `@default` tidak cocok dengan tipe data kolom |
| `E0302` | Validator | `@autoincrement` diterapkan pada kolom non-primary atau non-integer |
| `E0303` | Validator | Lebih dari satu `@primary` didefinisikan pada model |
| `E0305` | Validator | Model tidak memiliki definisi primary key `@primary` |

### 6. Kontrak Pembuatan Kode (Codegen)
- **`Create<Model>Request`**: Menegakkan keberadaan field wajib (`pub name: String`). Primary key dan timestamp diabaikan dari payload input.
- **`Update<Model>Request`**: Membungkus setiap field yang dapat diubah ke dalam `Option<T>` (`pub name: Option<String>`) untuk mendukung request HTTP PATCH secara parsial.

### 7. Referensi Perintah CLI
```bash
# Validasi sintaks dan integritas semantik skema:
syathir schema check

# Kompilasi skema menjadi model, DTO request, resource, dan migrasi:
syathir schema generate --dialect postgres

# Generate Admin Panel Vue 3 + Inertia + RBAC otomatis untuk semua model:
syathir schema admin

# Diff migrasi, cek drift DB live, export OpenAPI & TypeScript client:
syathir schema diff --dialect postgres
syathir schema drift
syathir schema export-openapi -o openapi.json
syathir schema ts -o web/api/client.ts

# Perintah pintas:
syathir generate
```
