# Syathir Language & Compiler Specification (v0.1)

This document formalizes the syntactic, lexical, semantic, and compiler architecture rules for `.syathir` schema definition files.

---

## 1. Compiler Architecture Pipeline

Syathir follows a decoupled, production-grade compiler pipeline:

```text
Source Text (.syathir)
         ↓
       Lexer (Tokens + Precise Spans)
         ↓
       Parser (Syntactic Grammar Check)
         ↓
  Domain-Neutral Syntax AST (ast::Schema)
         ↓
  Semantic Resolver & SymbolTable (symbols.rs)
         ↓
  Semantic Validator & Type Checker (validate.rs)
         ↓
  Semantic Intermediate Representation (ir::Schema)
         ├── SQL Codegen (Postgres / SQLite Dialects)
         └── Rust Codegen (SeaORM Models, FormRequests, Resources)
```

---

## 2. Lexical Rules

- **Whitespace**: Spaces, tabs, carriage returns, and newlines serve as token delimiters and are otherwise ignored.
- **Comments**: Single-line comments begin with `//` and extend to the end of the line. Multi-line comments are not supported.
- **Strings**: Enclosed in single (`'...'`) or double (`"..."`) quotes. Supports standard escape sequences (`\n`, `\t`, `\r`, `\\`, `\'`, `\"`).
- **Numbers**: Standard decimal integers (e.g. `10`, `-5`) or IEEE-754 floating-point numbers (e.g. `19.99`, `0.5`).

---

## 3. Identifiers & Keywords

- **Keywords**: `model`, `enum`
- **Identifier Syntax**: Must begin with an ASCII alphabetic character or underscore (`[a-zA-Z_]`), followed by alphanumeric characters or underscores (`[a-zA-Z0-9_]*`).
- **Conventions**:
  - Model & Enum names: `PascalCase` (e.g. `User`, `Order`, `OrderStatus`).
  - Enum variants: `PascalCase` (e.g. `Pending`, `Active`, `Shipped`).
  - Field names: `snake_case` (e.g. `id`, `user_id`, `created_at`).
  - Database tables: Pluralized `snake_case` (e.g. `users`, `orders`, `order_items`).

---

## 4. Primitive & Custom Types

| Type Keyword | Constraints / Modifiers | Description | SQL (Postgres) | SQL (SQLite) |
|---|---|---|---|---|
| `id` | - | 64-bit integer auto-generated identity | `BIGSERIAL PRIMARY KEY` | `INTEGER PRIMARY KEY AUTOINCREMENT` |
| `string` | `string(N)` | Variable-length UTF-8 text with max length | `VARCHAR(N)` | `VARCHAR(N)` |
| `text` | - | Unlimited length UTF-8 text | `TEXT` | `TEXT` |
| `int` | - | 64-bit signed integer | `BIGINT` | `INTEGER` |
| `decimal` | `decimal(P, S)` | Fixed-point numeric with precision and scale | `DECIMAL(P, S)` | `DECIMAL(P, S)` |
| `bool` | - | Boolean (`true` / `false`) | `BOOLEAN` | `INTEGER` |
| `datetime` | - | ISO-8601 Timestamp with timezone | `TIMESTAMPTZ` | `TEXT` |
| `[EnumName]` | - | Custom enum type defined via `enum Name { ... }` | `VARCHAR(50) CHECK (...)` | `VARCHAR(50) CHECK (...)` |

---

## 5. Model Directives, Composite Constraints & Syntactic Sugars

### Ergonomic Syntactic Sugars
- **`id` Shorthand**: Writing `id` alone on its line automatically expands to:
  `id id @primary @autoincrement`
- **`@timestamps`**: Automatically expands to:
  ```syathir
  created_at datetime @default(now)
  updated_at datetime @default(now)
  ```
- **`@soft_deletes`**: Automatically expands to:
  ```syathir
  deleted_at datetime?
  ```
- **`@tenant`**: Automatically designates the model as multi-tenant isolated under PostgreSQL Fail-Closed Row Level Security (RLS). Automatically injects:
  ```syathir
  tenant_id id @index
  location_id id @index
  ```
  And generates Fail-Closed RLS policies for PostgreSQL:
  ```sql
  ALTER TABLE <table_name> ENABLE ROW LEVEL SECURITY;
  ALTER TABLE <table_name> FORCE ROW LEVEL SECURITY;
  CREATE POLICY tenant_isolation_policy ON <table_name>
      USING (tenant_id = NULLIF(current_setting('app.current_tenant_id', true), '')::bigint);
  ```

### Multi-Column Composite Constraints
Models can define composite constraints directly in the model body:
- `@unique(col1, col2, ...)`: Generates composite unique constraints (`UNIQUE (col1, col2)`).
- `@index(col1, col2, ...)`: Generates composite indexes (`CREATE INDEX idx_table_col1_col2 ON table (col1, col2)`).

---

## 6. Standard Error Codes

| Code | Subsystem | Description |
|---|---|---|
| `E0001` | Parser | Syntax error (unexpected token, missing delimiter, or EOF). |
| `E0002` | Lexer | Unterminated string literal. |
| `E0003` | Lexer | Unexpected character or malformed lexical token. |
| `E0101` | Validator | Duplicate model definition in schema. |
| `E0102` | Validator | Duplicate field definition within a model. |
| `E0103` | Validator | Duplicate enum definition in schema. |
| `E0104` | Validator | Enum definition has empty variants. |
| `E0201` | Validator | Referenced model does not exist in schema (`@references`). |
| `E0202` | Validator | Referenced field does not exist in target model (`@references`). |
| `E0203` | Validator | Incompatible foreign key type between local and referenced field. |
| `E0204` | Validator | Column in composite directive (`@unique`/`@index`) does not exist in model. |
| `E0205` | Validator | Unknown type or enum referenced in field declaration. |
| `E0301` | Validator | Default value is incompatible with the field's declared type. |
| `E0302` | Validator | `@autoincrement` applied to a non-primary or non-integer field. |
| `E0303` | Validator | Model defines multiple primary keys (composite keys not supported). |
| `E0304` | Validator | Incompatible validation constraint (e.g. `@min` on text, `@email` on int). |
| `E0305` | Validator | Model has no `@primary` key defined. |

---

## 8. Diagnostic Output Format

Compiler diagnostics render visual code snippets with primary underlines, secondary cross-model labels, notes, and actionable suggestions:

```text
error[E0203]: incompatible foreign key type
 --> schema.syathir:12:5
  |
12 |     user_id string @references(User.id)
  |     ^^^^^^^^^^^^^^ incompatible foreign key type (local: `String(None)`)
  |
 2 |     id id @primary
  |     ------ target `User.id` defined here with type `Id`
  = note: local field `Order.user_id` has type `String(None)`, but target `User.id` has type `Id`
  = help: change `user_id` type to match `User.id`
```

---

## 9. Schema Evolution & Migration Diffing

Syathir separates **application code generation** from **database migration generation**:

- `syathir schema generate`: Compiles current schema into SeaORM models, FormRequest DTOs, and API Resources.
- `syathir migrate:diff [name]`: Computes structural differences between `.syathir.lock` (baseline snapshot) and `schema.syathir` (target), generating an incremental migration file (`-- migrate:up` and `-- migrate:down`) and updating `.syathir.lock`.

### Evolution Operations Supported:
1. **New Model**: Generates `CREATE TABLE` (up) and `DROP TABLE IF EXISTS` (down).
2. **Dropped Model**: Generates `DROP TABLE IF EXISTS` (up).
3. **Added Field**: Generates `ALTER TABLE <table_name> ADD COLUMN <col_def>;` (up) and `ALTER TABLE <table_name> DROP COLUMN <col_name>;` (down).
4. **Added Index / Unique Constraint**: Generates `CREATE [UNIQUE] INDEX <idx_name> ON <table_name> (<col>);` (up) and `DROP INDEX IF EXISTS <idx_name>;` (down).

---

## 10. Code Generation Targets & Module Architecture

When running `syathir generate` (or `syathir schema generate`), Syathir automatically builds a production-ready clean architecture tree:

- `src/models/<model>.rs` + `src/models/mod.rs`: Strongly-typed SeaORM ActiveModel, Model, and Column definitions.
- `src/http/requests/<model>_request.rs` + `src/http/requests/mod.rs`: `Create*Request` and `Update*Request` structs with declarative validation rules.
- `src/resources/<model>_resource.rs` + `src/resources/mod.rs`: Serialized API DTOs adhering to JSON API standards.
- `src/http/controllers/<model>_controller.rs` + `src/http/controllers/mod.rs`: Complete RESTful CRUD handlers (`index`, `show`, `store`, `update`, `destroy`) with pre-wired Axum `router()`.
- `src/factories/<model>_factory.rs` + `src/factories/mod.rs`: Type-safe test model factories with realistic deterministic mock defaults and tenant scope injection.
- Auto-aggregated `mod.rs` files automatically re-export all generated modules with zero import fatigue.

---

## 11. Full-Stack Inertia.js Protocol & Vue 3 Code Generation

Syathir provides first-class full-stack DX via the dedicated protocol adapter crate `syathir-inertia` (re-exported in `syathir::inertia` and `syathir-view`) and automated Vue 3 Single File Component (SFC) generation (`syathir generate --inertia`):

### Protocol Details:
- **Server Asset Versioning**: Controlled via `InertiaConfig::new(version)`. Every Inertia response automatically sends the current version in the `X-Inertia-Version` header.
- **Automated 409 Conflict Hard Reload**: When an Inertia `GET` request contains a stale `X-Inertia-Version`, the adapter automatically aborts execution and returns HTTP `409 Conflict` with `X-Inertia-Location: <current_url>` and `X-Inertia: true`, instructing the browser to execute a clean full window reload.
- **Smart Mutation Redirects**: Handlers calling `inertia.redirect(url)` automatically emit HTTP `303 See Other` for mutating requests (`POST`, `PUT`, `PATCH`, `DELETE`), ensuring the frontend client transitions to `GET`.
- **Location Abstraction**: `inertia.location(url)` seamlessly emits HTTP `409 Conflict` + `X-Inertia-Location` for Inertia visits and standard HTTP redirects for cold browsers.
- **Fail-Safe Serialization**: `inertia.render(component, props)` returns `Result<InertiaResponse, InertiaError>`, propagating serialization failures explicitly to HTTP 500 with zero silent `null` conversions.
- **Cold Browser Bootstrap**: Cold initial page requests automatically render HTML templates containing `<div id="app" data-page='...'></div>`.

### Generated Vue 3 Artifacts (`resources/js/`):
- `types/<model>.ts`: Full TypeScript interfaces (`<Model>`, `Create<Model>Input`, `Update<Model>Input`, and Enum unions).
- `Pages/<Model>/Index.vue`: Responsive Tailwind data table with instant client search filtering, status badges, view/edit links, and confirm-guarded Inertia `router.delete()` actions.
- `Pages/<Model>/Show.vue`: Structured detail card displaying record properties and relations with back navigation.
- `Pages/<Model>/Form.vue`: Unified reactive Create & Edit form using `@inertiajs/vue3` `useForm()`. Automatically creates typed HTML inputs (`text`, `textarea`, `number`, `checkbox`, `datetime-local`, `<select>` for Enums) and binds server validation errors (`form.errors.<field>`).
- **Rule 3 Compliance**: Strictly ZERO dummy fallback mocks (`.catch(() => ({ data: ... }))`). Every page consumes real server props.


---

## 12. OpenAPI v3.1 Specification Export

Syathir can export the complete API specification directly from the compiled Schema AST and IR:
```bash
syathir openapi:export --output openapi.json
# or
syathir schema export-openapi --output openapi.json
```

### Spec Capabilities:
- Compliant with **OpenAPI Specification v3.1.0**.
- Automatically generates RESTful operations:
  - `GET /api/{plural}` (list collection)
  - `POST /api/{plural}` (create item, consumes `Create{Model}Request`)
  - `GET /api/{plural}/{id}` (show item)
  - `PUT /api/{plural}/{id}` (update item, consumes `Update{Model}Request`)
  - `DELETE /api/{plural}/{id}` (destroy item)
- Maps schema fields and directives to OpenAPI 3.1 JSON Schema:
  - Numeric ranges (`@min` -> `minimum`, `@max` -> `maximum`)
  - String constraints (`string(N)` -> `maxLength`, `@email` -> `format: "email"`)
  - Custom Enums -> `type: "string", enum: [...]`
  - Global `ValidationError` response schema (HTTP 422).

---

## 13. Schema-Driven Model Factories & Test Seeders

Model factories (`src/factories/<model>_factory.rs`) generate mock data for integration testing and database seeders:
```bash
syathir add factory Order
```
- Automatically provides realistic deterministic defaults for all primitive types, timestamps, and enums.
- Automatically generates `tenant_id: 1` and `location_id: 1` on models marked with `@tenant`, preventing Fail-Closed RLS blocks during testing and seeding (Rule 4 & Rule 5).
- Provides a fluent builder API: `.set("status", "COMPLETED").make()`.



