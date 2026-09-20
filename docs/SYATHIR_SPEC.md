# Syathir Language & Compiler Specification / Spesifikasi Bahasa & Kompilator Syathir

<p align="center">
  <strong>Formal grammar, lexical structure, type mappings, diagnostics, and codegen specifications.</strong><br>
  <em>Spesifikasi formal tata bahasa, struktur leksikal, pemetaan tipe data, diagnostik, dan codegen Syathir.</em>
</p>

<p align="center">
  <a href="#english">English</a> • <a href="#bahasa-indonesia">Bahasa Indonesia</a>
</p>

---

<a name="english"></a>
## English

### 1. Compiler Pipeline Architecture
Syathir compiles declarative `.syathir` schema definitions through a multi-stage production pipeline:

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
         ├── SQL Codegen (PostgreSQL & SQLite Dialects)
         ├── Rust Codegen (SeaORM Models, FormRequests, Resources)
         ├── Vue 3 SFCs (Inertia.js CRUD Pages)
         └── OpenAPI v3.1 Specification JSON
```

### 2. Lexical Structure & Tokens
- **Whitespace**: Spaces, tabs, and newlines serve as delimiters and are skipped during lexing.
- **Comments**: Single-line comments begin with `//` and extend to the line end.
- **Strings**: Delimited by `'...'` or `"..."` with standard escape sequences (`\n`, `\t`, `\"`, `\\`).
- **Numbers**: Integer literals (`42`) and IEEE-754 floating-point numbers (`19.99`).

### 3. Primitive Type Mappings

| DSL Type | Syntax | SQLite Mapping | PostgreSQL Mapping | Rust Type |
|---|---|---|---|---|
| `id` | `id` | `INTEGER PRIMARY KEY AUTOINCREMENT` | `BIGSERIAL PRIMARY KEY` | `i64` |
| `string` | `string` / `string(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `String` |
| `text` | `text` | `TEXT` | `TEXT` | `String` |
| `int` | `int` | `INTEGER` | `BIGINT` | `i64` |
| `decimal` | `decimal(P, S)` | `DECIMAL(P, S)` | `NUMERIC(P, S)` | `f64` |
| `bool` | `bool` | `INTEGER` (0/1) | `BOOLEAN` | `bool` |
| `datetime` | `datetime` | `TEXT` (ISO-8601) | `TIMESTAMPTZ` | `String` |
| Custom Enum | `[EnumName]` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` | Rust `enum` |

### 4. Syntactic Sugars & Model Directives
- **`id` Shorthand**: Specifying `id` alone expands to `id id @primary @autoincrement`.
- **`@timestamps`**: Expands to `created_at datetime @default(now)` and `updated_at datetime @default(now)`.
- **`@soft_deletes`**: Expands to `deleted_at datetime?`.
- **`@tenant`**: Automatically designates the model as multi-tenant isolated. Injects `tenant_id id @index` and `location_id id @index`, and generates PostgreSQL Fail-Closed RLS policies:
  ```sql
  ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;
  ALTER TABLE {table} FORCE ROW LEVEL SECURITY;
  CREATE POLICY {table}_tenant_isolation_policy ON {table}
      FOR ALL USING (
          tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
          AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint
      );
  ```

### 5. Compiler Error Codes (`E0001` .. `E0305`)

| Error Code | Phase | Description |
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

---

<a name="bahasa-indonesia"></a>
## Bahasa Indonesia

### 1. Arsitektur Pipeline Kompilator
Syathir mengompilasi skema deklaratif `.syathir` melalui tahapan pipeline yang terstruktur dan deterministik:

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
         ├── Codegen SQL (Dialek PostgreSQL & SQLite)
         ├── Codegen Rust (Model SeaORM, FormRequest, Resource DTO)
         ├── Komponen Vue 3 SFC (Halaman CRUD Inertia.js)
         └── Spesifikasi OpenAPI v3.1 JSON
```

### 2. Struktur Leksikal & Token
- **Whitespace**: Spasi, tabulasi, dan enter berfungsi sebagai pemisah token dan dilewati saat proses lexing.
- **Komentar**: Komentar satu baris diawali dengan `//` hingga batas baris.
- **String**: Diapit tanda kutip tunggal `'...'` atau ganda `"..."` dengan dukungan escape sequence standar (`\n`, `\t`, `\"`, `\\`).
- **Angka**: Angka bulat (`42`) dan desimal floating-point IEEE-754 (`19.99`).

### 3. Pemetaan Tipe Primitif

| Tipe DSL | Sintaks | Pemetaan SQLite | Pemetaan PostgreSQL | Tipe Data Rust |
|---|---|---|---|---|
| `id` | `id` | `INTEGER PRIMARY KEY AUTOINCREMENT` | `BIGSERIAL PRIMARY KEY` | `i64` |
| `string` | `string` / `string(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `VARCHAR(255)` / `VARCHAR(N)` | `String` |
| `text` | `text` | `TEXT` | `TEXT` | `String` |
| `int` | `int` | `INTEGER` | `BIGINT` | `i64` |
| `decimal` | `decimal(P, S)` | `DECIMAL(P, S)` | `NUMERIC(P, S)` | `f64` |
| `bool` | `bool` | `INTEGER` (0/1) | `BOOLEAN` | `bool` |
| `datetime` | `datetime` | `TEXT` (ISO-8601) | `TIMESTAMPTZ` | `String` |
| Enum Kustom | `[EnumName]` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` | Rust `enum` |

### 4. Syntactic Sugar & Direktif Model
- **Shorthand `id`**: Menulis `id` saja dalam baris secara otomatis diekspansi menjadi `id id @primary @autoincrement`.
- **`@timestamps`**: Diekspansi menjadi `created_at datetime @default(now)` dan `updated_at datetime @default(now)`.
- **`@soft_deletes`**: Diekspansi menjadi `deleted_at datetime?`.
- **`@tenant`**: Secara otomatis menandai model sebagai tabel multi-tenant terisolasi. Menyuntikkan field `tenant_id id @index` dan `location_id id @index`, serta menghasilkan policy Fail-Closed RLS pada PostgreSQL:
  ```sql
  ALTER TABLE {table} ENABLE ROW LEVEL SECURITY;
  ALTER TABLE {table} FORCE ROW LEVEL SECURITY;
  CREATE POLICY {table}_tenant_isolation_policy ON {table}
      FOR ALL USING (
          tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint
          AND location_id = NULLIF(current_setting('app.current_location_id', true), '')::bigint
      );
  ```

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
