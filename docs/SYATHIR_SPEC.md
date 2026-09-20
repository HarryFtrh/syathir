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

- **Keywords**: `model`
- **Identifier Syntax**: Must begin with an ASCII alphabetic character or underscore (`[a-zA-Z_]`), followed by alphanumeric characters or underscores (`[a-zA-Z0-9_]*`).
- **Conventions**:
  - Model names: `PascalCase` (e.g. `User`, `Order`, `OrderItem`).
  - Field names: `snake_case` (e.g. `id`, `user_id`, `created_at`).
  - Database tables: Pluralized `snake_case` (e.g. `users`, `orders`, `order_items`).

---

## 4. Primitive Types

| Type Keyword | Constraints / Modifiers | Description | SQL (Postgres) | SQL (SQLite) |
|---|---|---|---|---|
| `id` | - | 64-bit integer auto-generated identity | `BIGSERIAL PRIMARY KEY` | `INTEGER PRIMARY KEY AUTOINCREMENT` |
| `string` | `string(N)` | Variable-length UTF-8 text with max length | `VARCHAR(N)` | `TEXT` |
| `text` | - | Unlimited length UTF-8 text | `TEXT` | `TEXT` |
| `int` | - | 64-bit signed integer | `BIGINT` | `INTEGER` |
| `decimal` | `decimal(P, S)` | Fixed-point numeric with precision and scale | `DECIMAL(P, S)` | `NUMERIC(P, S)` |
| `bool` | - | Boolean (`true` / `false`) | `BOOLEAN` | `INTEGER` |
| `datetime` | - | UTC Timestamp with timezone | `TIMESTAMPTZ` | `DATETIME` |

---

## 5. Model & Field Syntax

```syathir
model ModelName {
    field_name field_type? [@attribute ...]
}
```

- **Nullability / Optionality**: A question mark `?` immediately following the field type denotes an optional/nullable field.
  - Example: `bio text?` allows `NULL` in SQL and maps to `Option<String>` in Rust.
- Every model must define **exactly one** `@primary` key.

---

## 6. Attributes & Directives

| Attribute | Arguments | Scope | Description |
|---|---|---|---|
| `@primary` | None | Field | Designates the single primary key of the model. |
| `@autoincrement` | None | Field | Specifies auto-incrementing integer identifier behavior. |
| `@unique` | None | Field | Enforces a unique database constraint / index. |
| `@index` | None | Field | Creates an index on the column for query acceleration. |
| `@references` | `(TargetModel.field [, on_delete = "action"])` | Field | Defines a foreign key constraint referencing another model's field. Supported `on_delete`: `"cascade"`, `"set_null"`, `"restrict"`. |
| `@default` | `(value)` | Field | Sets default value (`now`, integer, float, boolean, string, or `null`). |
| `@min` | `(number)` | Field | FormRequest validation constraint: minimum numeric value. |
| `@max` | `(number)` | Field | FormRequest validation constraint: maximum numeric value or string length. |
| `@email` | None | Field | FormRequest validation constraint: requires valid email format. |

---

## 7. Stable Compiler Error Codes

The Syathir compiler provides rustc-grade diagnostics with stable diagnostic error codes:

| Code | Subsystem | Description |
|---|---|---|
| `E0001` | Parser | Syntax error (unexpected token, missing delimiter, or EOF). |
| `E0002` | Lexer | Unterminated string literal. |
| `E0003` | Lexer | Unexpected character or malformed lexical token. |
| `E0101` | Validator | Duplicate model definition in schema. |
| `E0102` | Validator | Duplicate field definition within a model. |
| `E0201` | Validator | Referenced model does not exist in schema (`@references`). |
| `E0202` | Validator | Referenced field does not exist in target model (`@references`). |
| `E0203` | Validator | Incompatible foreign key type between local and referenced field. |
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

